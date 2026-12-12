#!/usr/bin/env pwsh

# ═══════════════════════════════════════════════════════════════════
# CROSS-PLATFORM: This script must run on Linux, macOS, and Windows.
# - Use $IsWindows / $IsLinux / $IsMacOS for platform detection.
# - Use "($IsWindows -or $env:OS -eq 'Windows_NT')" for PS 5.1 compat.
# - Windows-only env vars ($env:TEMP) need $env:TMPDIR fallback.
# - Guard "chcp" and other Windows-only commands behind platform checks.
# ═══════════════════════════════════════════════════════════════════
<#
.SYNOPSIS
    Unit tests for the non-interactive confirmation helpers in
    bin/release/trigger-release.ps1.

.DESCRIPTION
    Extracts Get-NonInteractiveFlag and Confirm-Step via PowerShell's AST
    parser and tests them in isolation — no git, no gh, no network.

    Covers: the canonical BROWSER4_RELEASE_YES switch, the legacy
            BROWSER4_RELEASE_ASSUME_YES alias (the name bin/release/README.md
            documented for several releases after the rename — automation
            written against those docs must keep working instead of falling
            through to Read-Host and dying in a NonInteractive host),
            precedence when both names are set, auto-skip of the optional
            release-message prompt, and delegation to Read-Host when no flag
            is set.

    Also guards the documentation itself: README.md has to name the canonical
    switch, and may only mention the alias as a legacy name. The regression
    this file exists for was a silent doc/implementation drift.

    Run standalone:
        pwsh bin/release/tests/trigger-release.tests.ps1

    Run via runner:
        pwsh bin/test.ps1 ps
#>

[CmdletBinding()]
param()

$ErrorActionPreference = 'Continue'

# -------------------------------------------------------------------
# Resolve paths
# -------------------------------------------------------------------
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$TestUtilsModule = Join-Path $ScriptDir '..\..\..\browser4-tests\tests-production\test-utils.psm1'
$TriggerScriptPath = Join-Path $ScriptDir '..\trigger-release.ps1'
$ReadmePath = Join-Path $ScriptDir '..\README.md'

# -------------------------------------------------------------------
# Load shared test utilities
# -------------------------------------------------------------------
if (Test-Path $TestUtilsModule) {
    Import-Module $TestUtilsModule -Force
    Start-TestSession -Name 'trigger-release-helpers'
    Write-TestHeader -Name 'trigger-release-helpers'
} else {
    Write-Host "WARNING: test-utils.psm1 not found at $TestUtilsModule — running in standalone mode." -ForegroundColor Yellow
    $script:__PassCount = 0
    $script:__FailCount = 0
    function Register-CliResult {
        param($Label, $ExitCode, $Elapsed, $OutputLines)
        if ($ExitCode -eq 0) { $script:__PassCount++ } else { $script:__FailCount++ }
        Write-Host "    ${Label}: ExitCode=$ExitCode" -ForegroundColor DarkGray
    }
    function Finish-TestSession { $script:__FailCount }
}

# -------------------------------------------------------------------
# Content-based assertion helpers
# -------------------------------------------------------------------
$script:ContentFailures = 0

function Assert-Returns {
    param(
        [string]$Label,
        $Actual,
        $Expected,
        [string]$Description = ''
    )
    $passed = ($Actual -eq $Expected) -or
              ($null -eq $Actual -and $null -eq $Expected)
    $exitCode = if ($passed) { 0 } else { 1 }
    $detail = if ($Description) { $Description } else { "expected=$Expected actual=$Actual" }
    if ($passed) {
        Write-Host "    ✅ $Label" -ForegroundColor Green
    } else {
        Write-Host "    ❌ $Label — $detail" -ForegroundColor Red
        $script:ContentFailures++
    }
    if (Get-Command Register-CliResult -ErrorAction SilentlyContinue) {
        Register-CliResult -Label $Label -ExitCode $exitCode -Elapsed ([TimeSpan]::Zero)
    }
}

function Assert-Match {
    param(
        [string]$Label,
        [string]$Haystack,
        [string]$Pattern
    )
    $passed = $Haystack -match $Pattern
    if ($passed) {
        Write-Host "    ✅ $Label" -ForegroundColor Green
    } else {
        Write-Host "    ❌ $Label — should match pattern '$Pattern'" -ForegroundColor Red
        $script:ContentFailures++
    }
    $exitCode = if ($passed) { 0 } else { 1 }
    if (Get-Command Register-CliResult -ErrorAction SilentlyContinue) {
        Register-CliResult -Label $Label -ExitCode $exitCode -Elapsed ([TimeSpan]::Zero)
    }
}

function Assert-NotMatch {
    param(
        [string]$Label,
        [string]$Haystack,
        [string]$Pattern
    )
    $passed = $Haystack -notmatch $Pattern
    if ($passed) {
        Write-Host "    ✅ $Label" -ForegroundColor Green
    } else {
        Write-Host "    ❌ $Label — should NOT match pattern '$Pattern'" -ForegroundColor Red
        $script:ContentFailures++
    }
    $exitCode = if ($passed) { 0 } else { 1 }
    if (Get-Command Register-CliResult -ErrorAction SilentlyContinue) {
        Register-CliResult -Label $Label -ExitCode $exitCode -Elapsed ([TimeSpan]::Zero)
    }
}

# -------------------------------------------------------------------
# Extract function definitions from trigger-release.ps1 via AST parser
# -------------------------------------------------------------------
function Get-FunctionsFromScript {
    param([string]$ScriptPath, [string[]]$FunctionNames)

    if (-not (Test-Path $ScriptPath)) {
        Write-Host "ERROR: Script not found: $ScriptPath" -ForegroundColor Red
        throw "Script not found: $ScriptPath"
    }

    $tokens = $null
    $errors = $null
    $ast = [System.Management.Automation.Language.Parser]::ParseFile(
        $ScriptPath, [ref]$tokens, [ref]$errors
    )

    if ($errors.Count -gt 0) {
        Write-Host "ERROR: Parse errors in $ScriptPath" -ForegroundColor Red
        foreach ($e in $errors) {
            Write-Host "  $($e.Message)" -ForegroundColor Red
        }
        throw "Failed to parse $ScriptPath"
    }

    $funcDefs = $ast.FindAll({
        param($node) $node -is [System.Management.Automation.Language.FunctionDefinitionAst]
    }, $true)

    $extracted = @()
    foreach ($name in $FunctionNames) {
        $def = $funcDefs | Where-Object { $_.Name -eq $name } | Select-Object -First 1
        if ($def) {
            $extracted += $def.Extent.Text
        } else {
            Write-Host "WARNING: Function '$name' not found in $ScriptPath" -ForegroundColor Yellow
        }
    }

    Write-Host "Extracted $($extracted.Count)/$($FunctionNames.Count) function(s) from $([System.IO.Path]::GetFileName($ScriptPath))" -ForegroundColor DarkGray
    return $extracted -join "`n`n"
}

# -------------------------------------------------------------------
# Environment isolation
# -------------------------------------------------------------------
# The flags are process-wide, so every case sets exactly the names it needs
# and the runner's own environment is restored before the process exits.
$script:FlagNames = @('BROWSER4_RELEASE_YES', 'BROWSER4_RELEASE_ASSUME_YES')
$script:SavedFlags = @{}
foreach ($name in $script:FlagNames) {
    $script:SavedFlags[$name] = [Environment]::GetEnvironmentVariable($name)
}

function Clear-ReleaseFlags {
    foreach ($name in $script:FlagNames) {
        Remove-Item -Path "env:$name" -ErrorAction SilentlyContinue
    }
}

function Set-ReleaseFlag {
    param([string]$Name, [string]$Value)
    Set-Item -Path "env:$Name" -Value $Value
}

# Confirm-Step falls back to Read-Host when no flag is set. The interactive
# branch is covered by shadowing the cmdlet with a script-scoped function
# (function lookup happens before the cmdlet lookup), so the test never blocks
# on stdin.
$script:MockReadHostResult = 'n'
function Read-Host {
    param([string]$Prompt)
    Write-Host "    (mock Read-Host: '$Prompt' -> '$($script:MockReadHostResult)')" -ForegroundColor DarkGray
    return $script:MockReadHostResult
}

# -------------------------------------------------------------------
# Load functions
# -------------------------------------------------------------------
Write-Host "Source : $TriggerScriptPath" -ForegroundColor DarkGray

$funcText = Get-FunctionsFromScript -ScriptPath $TriggerScriptPath `
    -FunctionNames @('Get-NonInteractiveFlag', 'Confirm-Step', 'Test-ReleaseWingetManifest')

Invoke-Expression $funcText

# Loud guard: if a function is renamed or moved, every assertion below would
# either error out or silently disappear. Fail here, with the reason named.
Assert-Returns -Label 'LOAD: Get-NonInteractiveFlag extracted from the script' `
    -Actual ([bool](Get-Command 'Get-NonInteractiveFlag' -ErrorAction SilentlyContinue)) -Expected $true
Assert-Returns -Label 'LOAD: Confirm-Step extracted from the script' `
    -Actual ([bool](Get-Command 'Confirm-Step' -ErrorAction SilentlyContinue)) -Expected $true
Assert-Returns -Label 'LOAD: Test-ReleaseWingetManifest extracted from the script' `
    -Actual ([bool](Get-Command 'Test-ReleaseWingetManifest' -ErrorAction SilentlyContinue)) -Expected $true

Write-Host ''

# ===================================================================
# TESTS: Get-NonInteractiveFlag (name resolution)
# ===================================================================
Write-Host "━━━ Get-NonInteractiveFlag: canonical name, alias, precedence ━━━" -ForegroundColor Cyan

Clear-ReleaseFlags
Assert-Returns -Label 'FLAG none: no flag set => empty (interactive)' `
    -Actual (Get-NonInteractiveFlag) -Expected ''

Set-ReleaseFlag -Name 'BROWSER4_RELEASE_YES' -Value '1'
Assert-Returns -Label 'FLAG canonical: BROWSER4_RELEASE_YES=1 is reported as canonical' `
    -Actual (Get-NonInteractiveFlag) -Expected 'BROWSER4_RELEASE_YES'

Clear-ReleaseFlags
Set-ReleaseFlag -Name 'BROWSER4_RELEASE_ASSUME_YES' -Value '1'
Assert-Returns -Label 'FLAG alias: legacy BROWSER4_RELEASE_ASSUME_YES is still honoured' `
    -Actual (Get-NonInteractiveFlag) -Expected 'BROWSER4_RELEASE_ASSUME_YES'

# Both set: the canonical name is the one reported (it decides the semantics).
Set-ReleaseFlag -Name 'BROWSER4_RELEASE_YES' -Value '1'
Assert-Returns -Label 'FLAG precedence: canonical wins when both are set' `
    -Actual (Get-NonInteractiveFlag) -Expected 'BROWSER4_RELEASE_YES'

# Truthy values other than '1' behave like the documented '=1' (any non-empty
# string is on) — existing automation setting "true"/"yes" must not regress.
Clear-ReleaseFlags
Set-ReleaseFlag -Name 'BROWSER4_RELEASE_YES' -Value 'true'
Assert-Returns -Label 'FLAG canonical: any non-empty value is on' `
    -Actual (Get-NonInteractiveFlag) -Expected 'BROWSER4_RELEASE_YES'

Clear-ReleaseFlags
Set-ReleaseFlag -Name 'BROWSER4_RELEASE_ASSUME_YES' -Value 'yes'
Assert-Returns -Label 'FLAG alias: any non-empty value is on' `
    -Actual (Get-NonInteractiveFlag) -Expected 'BROWSER4_RELEASE_ASSUME_YES'

# Empty strings are off (an explicitly blank variable must not auto-confirm).
Clear-ReleaseFlags
Set-ReleaseFlag -Name 'BROWSER4_RELEASE_YES' -Value ''
Assert-Returns -Label 'FLAG canonical: empty value => off' `
    -Actual (Get-NonInteractiveFlag) -Expected ''
Set-ReleaseFlag -Name 'BROWSER4_RELEASE_ASSUME_YES' -Value ''
Assert-Returns -Label 'FLAG alias: empty value => off' `
    -Actual (Get-NonInteractiveFlag) -Expected ''

# ===================================================================
# TESTS: Confirm-Step (prompt behaviour)
# ===================================================================
Write-Host "━━━ Confirm-Step: auto-confirm, auto-skip, interactive fallback ━━━" -ForegroundColor Cyan

Clear-ReleaseFlags

# No flag: the interactive path is delegated to Read-Host.
$script:MockReadHostResult = 'n'
Assert-Returns -Label 'STEP interactive: no flag delegates to Read-Host (n)' `
    -Actual (Confirm-Step 'Continue anyway? (y/n)') -Expected 'n'
$script:MockReadHostResult = 'y'
Assert-Returns -Label 'STEP interactive: no flag delegates to Read-Host (y)' `
    -Actual (Confirm-Step 'Continue anyway? (y/n)') -Expected 'y'

# Canonical flag: yes/no prompts auto-confirm without touching Read-Host.
Set-ReleaseFlag -Name 'BROWSER4_RELEASE_YES' -Value '1'
$script:MockReadHostResult = 'n'   # must be ignored
Assert-Returns -Label 'STEP canonical: y/n prompt auto-confirms with y' `
    -Actual (Confirm-Step 'Continue anyway? (y/n)') -Expected 'y'

# Legacy alias: the documented-then-renamed name has to behave identically,
# otherwise automation written against README would hit Read-Host and throw.
Clear-ReleaseFlags
Set-ReleaseFlag -Name 'BROWSER4_RELEASE_ASSUME_YES' -Value '1'
Assert-Returns -Label 'STEP alias: y/n prompt auto-confirms with y' `
    -Actual (Confirm-Step 'Continue anyway? (y/n)') -Expected 'y'
Assert-Returns -Label 'STEP alias: prompt with a default returns the default' `
    -Actual (Confirm-Step 'Enter release message (optional, press Enter to skip)' 'skip-me') -Expected 'skip-me'

# The release-message prompt passes an EMPTY default and must auto-skip to it.
# Regression: testing the default for truthiness instead of testing that the
# parameter was bound returned 'y', which annotated the tag with a literal "y"
# and prepended that to the GitHub release body.
Clear-ReleaseFlags
Set-ReleaseFlag -Name 'BROWSER4_RELEASE_YES' -Value '1'
Assert-Returns -Label 'STEP canonical: empty default auto-skips to empty (lightweight tag)' `
    -Actual (Confirm-Step 'Enter release message (optional, press Enter to skip)' '') -Expected ''

Clear-ReleaseFlags
Set-ReleaseFlag -Name 'BROWSER4_RELEASE_ASSUME_YES' -Value '1'
Assert-Returns -Label 'STEP alias: empty default auto-skips to empty (lightweight tag)' `
    -Actual (Confirm-Step 'Enter release message (optional, press Enter to skip)' '') -Expected ''

# An explicit default survives on both names.
Clear-ReleaseFlags
Set-ReleaseFlag -Name 'BROWSER4_RELEASE_YES' -Value '1'
Assert-Returns -Label 'STEP canonical: explicit default is returned' `
    -Actual (Confirm-Step 'Enter release message' 'my notes') -Expected 'my notes'

# Several auto-confirmed prompts in a row stay consistent (regression: the
# flag used to be re-read per call, and a partially-set environment produced
# mixed answers within one release run).
Clear-ReleaseFlags
Set-ReleaseFlag -Name 'BROWSER4_RELEASE_YES' -Value '1'
$script:MockReadHostResult = 'n'
$seq = @(1..5 | ForEach-Object { Confirm-Step "Confirm step $_ ? (y/n)" })
Assert-Returns -Label 'STEP canonical: five prompts all auto-confirm' `
    -Actual (($seq | Where-Object { $_ -ne 'y' }).Count) -Expected 0

Clear-ReleaseFlags

# ===================================================================
# TESTS: documentation / implementation consistency
# ===================================================================
Write-Host "━━━ README/script: the documented switch is the implemented one ━━━" -ForegroundColor Cyan

$scriptErrors = $null
$null = [System.Management.Automation.Language.Parser]::ParseFile(
    $TriggerScriptPath, [ref]$null, [ref]$scriptErrors
)
Assert-Returns -Label 'DOC script: trigger-release.ps1 parses without syntax errors' `
    -Actual ($scriptErrors.Count -eq 0) -Expected $true

$scriptText = Get-Content -Path $TriggerScriptPath -Raw
$readmeText = Get-Content -Path $ReadmePath -Raw

Assert-Match -Label 'DOC script: reads the canonical BROWSER4_RELEASE_YES' `
    -Haystack $scriptText -Pattern '\$env:BROWSER4_RELEASE_YES'
Assert-Match -Label 'DOC README: documents BROWSER4_RELEASE_YES=1' `
    -Haystack $readmeText -Pattern 'BROWSER4_RELEASE_YES=1'

# The alias may only appear as a legacy name — never as the switch to use.
Assert-Match -Label 'DOC README: mentions the alias (kept for compatibility)' `
    -Haystack $readmeText -Pattern 'BROWSER4_RELEASE_ASSUME_YES'
$aliasLines = @($readmeText -split "`r?`n" | Where-Object { $_ -match 'BROWSER4_RELEASE_ASSUME_YES' })
$aliasLinesUnexplained = @($aliasLines | Where-Object { $_ -notmatch '(?i)legacy|pre-rename|alias' })
Assert-Returns -Label 'DOC README: every alias mention is labelled legacy/alias' `
    -Actual $aliasLinesUnexplained.Count -Expected 0 `
    -Description "unexplained lines: $($aliasLinesUnexplained -join ' | ')"

# The migration warning and the auto-skip contract are what make the alias
# safe to keep: both are asserted so a later cleanup cannot drop either.
Assert-Match -Label 'DOC script: legacy alias emits a migration warning' `
    -Haystack $scriptText -Pattern 'BROWSER4_RELEASE_ASSUME_YES is a legacy alias'
Assert-Match -Label 'DOC script: message prompt uses the presence test for auto-skip' `
    -Haystack $scriptText -Pattern 'PSBoundParameters\.ContainsKey\(''Default''\)'

# ===================================================================
# TESTS: main sync is unconditional (every release syncs main)
# ===================================================================
Write-Host "━━━ Main sync: automatic on every release (no flag) ━━━" -ForegroundColor Cyan

# The standing rule (AGENTS.md "Releasing", bin/release/README.md): a release
# must leave main at the released commit, so the trigger fast-forwards main to
# HEAD before creating the tag — passing -SyncMain must never be required.
# Regression this guards: main silently drifted behind the 4.15.x release
# branch for weeks because the sync was opt-in and the default was to warn and
# continue without it.
Assert-Match -Label 'MAIN script: fast-forwards main via HEAD:main push (no branch switch)' `
    -Haystack $scriptText -Pattern 'git push \$remote "HEAD:main"'
Assert-Match -Label 'MAIN script: aborts when main has commits not in HEAD' `
    -Haystack $scriptText -Pattern 'Cannot sync main'
Assert-Match -Label 'MAIN script: tells the operator to merge origin/main first' `
    -Haystack $scriptText -Pattern 'Merge \$remote/main into \$currentBranch'
Assert-NotMatch -Label 'MAIN script: no continue-without-syncing prompt for main drift' `
    -Haystack $scriptText -Pattern 'Continue with the release anyway\?'
Assert-Match -Label 'MAIN script: -SyncMain still accepted (compatibility)' `
    -Haystack $scriptText -Pattern '\[switch\]\$SyncMain'
Assert-Match -Label 'MAIN script: -SyncMain is documented as a no-op' `
    -Haystack $scriptText -Pattern '-SyncMain is a no-op'

Assert-Match -Label 'MAIN README: states every release syncs main' `
    -Haystack $readmeText -Pattern 'every release syncs main'
Assert-Match -Label 'MAIN README: states the trigger fast-forwards main to HEAD' `
    -Haystack $readmeText -Pattern 'fast-forwards main to HEAD'
Assert-Match -Label 'MAIN README: states main is synced again after the bump' `
    -Haystack $readmeText -Pattern 'fast-forwards .main. to the new\s+tip'
Assert-NotMatch -Label 'MAIN README: no longer asks users to pass -SyncMain' `
    -Haystack $readmeText -Pattern '-SyncMain'

# ===================================================================
# TESTS: the annotated tag keeps its markdown '###' section headings
# ===================================================================
Write-Host "━━━ Tag message: curated '###' headings survive git's cleanup ━━━" -ForegroundColor Cyan

# Regression this guards: v4.16.10 shipped as one unlabelled bullet list.
# `git tag -a -m` defaults to `--cleanup=strip`, which treats every line
# starting with '#' as a comment and drops it — so '### Features' and friends
# vanished from the tag message, and release.yml (which prepends that message
# into the GitHub Release body) could only publish the bare bullets.
Assert-Match -Label 'TAGMSG script: creates the annotated tag with --cleanup=whitespace' `
    -Haystack $scriptText -Pattern 'git tag -a \$newTag -m \$effectiveMessage --cleanup=whitespace'

# Prove the flag is what preserves the headings, not a git-version accident:
# same message, same repository, only the cleanup mode differs.
$gitCmd = Get-Command git -ErrorAction SilentlyContinue
if (-not $gitCmd) {
    Write-Host "    SKIP: git not on PATH — cannot verify the cleanup mode end to end." -ForegroundColor Yellow
} else {
    $probeRoot = Join-Path ([System.IO.Path]::GetTempPath()) "b4-tagmsg-$([guid]::NewGuid().ToString('N').Substring(0,8))"
    New-Item -ItemType Directory -Path $probeRoot -Force | Out-Null
    try {
        & git -C $probeRoot init --quiet 2>&1 | Out-Null
        & git -C $probeRoot -c user.name=test -c user.email=test@example.invalid commit --quiet --allow-empty -m 'init' 2>&1 | Out-Null
        $probeMessage = "Browser4 v0.0.0`n`n### Features`n- a feature`n`n### Fixes`n- a fix"

        & git -C $probeRoot -c user.name=test -c user.email=test@example.invalid tag -a strip-probe -m $probeMessage 2>&1 | Out-Null
        $stripped = (& git -C $probeRoot tag -l --format='%(contents)' strip-probe) -join "`n"

        & git -C $probeRoot -c user.name=test -c user.email=test@example.invalid tag -a keep-probe -m $probeMessage --cleanup=whitespace 2>&1 | Out-Null
        $kept = (& git -C $probeRoot tag -l --format='%(contents)' keep-probe) -join "`n"

        Assert-Returns -Label 'TAGMSG git default: strip mode drops the ### headings (the bug)' `
            -Actual $stripped.Contains('### Features') -Expected $false
        Assert-Returns -Label 'TAGMSG git --cleanup=whitespace: keeps the ### headings' `
            -Actual $kept.Contains('### Features') -Expected $true
        $missingSections = @('### Features', '### Fixes' | Where-Object { -not $kept.Contains($_) })
        Assert-Returns -Label 'TAGMSG git --cleanup=whitespace: keeps every section heading' `
            -Actual $missingSections.Count -Expected 0
        Assert-Returns -Label 'TAGMSG git --cleanup=whitespace: keeps the bullet lines' `
            -Actual ($kept.Contains('- a feature') -and $kept.Contains('- a fix')) -Expected $true
    } finally {
        Remove-Item -Path $probeRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Assert-Match -Label 'TAGMSG README: documents the heading-preserving cleanup mode' `
    -Haystack $readmeText -Pattern 'cleanup=whitespace'

# ===================================================================
# TESTS: winget manifest gate (missing manifest must fail before the tag)
# ===================================================================
Write-Host "━━━ Winget manifest: caught before the tag, not 30 minutes into CI ━━━" -ForegroundColor Cyan

# Regression this guards: v4.17.1, v4.17.2, v4.17.3 and v4.17.4 all pushed the
# tag, published browser4-cli to npm, built for ~30 minutes and then died in
# release.yml's "Stamp winget installer hash" step, because
# cli/browser4-launcher/installer/winget/Browser4/<version>/ did not exist.
# Every one of those releases needed a second run. The gate has to reject the
# same conditions while the tag is still local.

$script:WingetTempRoot = Join-Path ([System.IO.Path]::GetTempPath()) `
    "b4-winget-gate-$([guid]::NewGuid().ToString('N').Substring(0, 8))"

function New-WingetManifestFixture {
    param(
        [string]$Version,
        [string]$PackageVersion = $Version,
        [string]$InstallerUrlVersion = $Version,
        [string]$SkipFile = ''
    )

    $dir = Join-Path $script:WingetTempRoot "cli/browser4-launcher/installer/winget/Browser4/$Version"
    New-Item -ItemType Directory -Path $dir -Force | Out-Null

    $files = @{
        'Browser4.yaml'              = "PackageIdentifier: PlatonAI.Browser4`nPackageVersion: $PackageVersion`nDefaultLocale: en-US`nManifestType: version`nManifestVersion: 1.5.0`n"
        'Browser4.locale.en-US.yaml' = "PackageIdentifier: PlatonAI.Browser4`nPackageVersion: $PackageVersion`nPackageLocale: en-US`nManifestType: defaultLocale`nManifestVersion: 1.5.0`n"
        'Browser4.locale.zh-CN.yaml' = "PackageIdentifier: PlatonAI.Browser4`nPackageVersion: $PackageVersion`nPackageLocale: zh-CN`nManifestType: locale`nManifestVersion: 1.5.0`n"
        'Browser4.installer.yaml'    = @"
PackageIdentifier: PlatonAI.Browser4
PackageVersion: $PackageVersion
ManifestType: installer
ManifestVersion: 1.5.0

Installers:
  - Architecture: x64
    InstallerType: inno
    InstallerUrl: https://github.com/platonai/Browser4/releases/download/v$InstallerUrlVersion/Browser4-Setup-$InstallerUrlVersion-x64.exe
    InstallerSha256: 0000000000000000000000000000000000000000000000000000000000000000
"@
    }

    foreach ($name in $files.Keys) {
        if ($name -eq $SkipFile) { continue }
        Set-Content -LiteralPath (Join-Path $dir $name) -Value $files[$name] -NoNewline:$false
    }
}

try {
    # Green path: a complete, current manifest.
    New-WingetManifestFixture -Version '9.9.1'
    $wingetOk = Test-ReleaseWingetManifest -RepoRoot $script:WingetTempRoot -Version '9.9.1'
    Assert-Returns -Label 'WINGET matching manifest: required' -Actual $wingetOk.Required -Expected $true
    Assert-Returns -Label 'WINGET matching manifest: passes' -Actual $wingetOk.Ok -Expected $true
    Assert-Returns -Label 'WINGET matching manifest: no issues' -Actual $wingetOk.Issues.Count -Expected 0

    # No directory at all — the exact v4.17.x failure.
    $wingetMissing = Test-ReleaseWingetManifest -RepoRoot $script:WingetTempRoot -Version '9.9.2'
    Assert-Returns -Label 'WINGET missing directory: fails' -Actual $wingetMissing.Ok -Expected $false
    Assert-Match -Label 'WINGET missing directory: names the version' `
        -Haystack ($wingetMissing.Issues -join ' ') -Pattern ([regex]::Escape('No winget manifest for 9.9.2'))
    Assert-Match -Label 'WINGET missing directory: says how to fix it' `
        -Haystack ($wingetMissing.Issues -join ' ') -Pattern ([regex]::Escape('new-winget-manifest.ps1'))

    # Half-copied directory: one of the four files never made it.
    New-WingetManifestFixture -Version '9.9.3' -SkipFile 'Browser4.locale.zh-CN.yaml'
    $wingetHalf = Test-ReleaseWingetManifest -RepoRoot $script:WingetTempRoot -Version '9.9.3'
    Assert-Returns -Label 'WINGET missing file: fails' -Actual $wingetHalf.Ok -Expected $false
    Assert-Match -Label 'WINGET missing file: is named in the issue' `
        -Haystack ($wingetHalf.Issues -join ' ') -Pattern ([regex]::Escape('Browser4.locale.zh-CN.yaml'))

    # Copied directory, PackageVersion left behind.
    New-WingetManifestFixture -Version '9.9.4' -PackageVersion '9.9.3'
    $wingetPv = Test-ReleaseWingetManifest -RepoRoot $script:WingetTempRoot -Version '9.9.4'
    Assert-Returns -Label 'WINGET stale PackageVersion: fails' -Actual $wingetPv.Ok -Expected $false
    Assert-Match -Label 'WINGET stale PackageVersion: is reported' `
        -Haystack ($wingetPv.Issues -join ' ') -Pattern ([regex]::Escape('PackageVersion is not 9.9.4'))

    # Copied directory, InstallerUrl left behind (release.yml stamps the hash of
    # the asset at this URL, so a stale URL silently points winget elsewhere).
    New-WingetManifestFixture -Version '9.9.5' -InstallerUrlVersion '9.9.4'
    $wingetUrl = Test-ReleaseWingetManifest -RepoRoot $script:WingetTempRoot -Version '9.9.5'
    Assert-Returns -Label 'WINGET stale InstallerUrl: fails' -Actual $wingetUrl.Ok -Expected $false
    Assert-Match -Label 'WINGET stale InstallerUrl: is reported' `
        -Haystack ($wingetUrl.Issues -join ' ') -Pattern 'InstallerUrl must be'

    # Prereleases skip the installer job entirely, so they must not be gated.
    $wingetRc = Test-ReleaseWingetManifest -RepoRoot $script:WingetTempRoot -Version '9.9.6-rc.1'
    Assert-Returns -Label 'WINGET prerelease: not required' -Actual $wingetRc.Required -Expected $false
    Assert-Returns -Label 'WINGET prerelease: passes without a directory' -Actual $wingetRc.Ok -Expected $true
    $wingetAlpha = Test-ReleaseWingetManifest -RepoRoot $script:WingetTempRoot -Version '9.9.7-alpha.2'
    Assert-Returns -Label 'WINGET alpha: not required' -Actual $wingetAlpha.Required -Expected $false

    # The real repo: the version about to be released must already carry its
    # manifest. This is the assertion that would have stopped v4.17.4.
    $repoRootForWinget = Split-Path -Parent (Split-Path -Parent (Split-Path -Parent $ScriptDir))
    $versionFile = Join-Path $repoRootForWinget 'VERSION'
    Assert-Returns -Label 'WINGET repo: VERSION exists' -Actual (Test-Path -LiteralPath $versionFile) -Expected $true
    if (Test-Path -LiteralPath $versionFile) {
        $repoVersion = (Get-Content -LiteralPath $versionFile -Raw).Trim() -replace '-SNAPSHOT$', ''
        $repoWinget = Test-ReleaseWingetManifest -RepoRoot $repoRootForWinget -Version $repoVersion
        if ($repoWinget.Required) {
            Assert-Returns -Label "WINGET repo: manifest committed for v$repoVersion" `
                -Actual $repoWinget.Ok -Expected $true `
                -Description ($repoWinget.Issues -join '; ')
        } else {
            Write-Host "    (skipped — v$repoVersion is a prerelease)" -ForegroundColor DarkGray
        }
    }

    # The gate must actually block: -Apply has to abort, and dry-run has to warn
    # instead of pretending a manifest-less release would work.
    Assert-Match -Label 'WINGET script: -Apply refuses to tag without a manifest' `
        -Haystack $scriptText -Pattern 'Refusing to tag'
    Assert-Match -Label 'WINGET script: dry-run warns and continues' `
        -Haystack $scriptText -Pattern 'a real release \(-Apply\) would abort here'
    Assert-Match -Label 'WINGET script: gate runs before the tag is created' `
        -Haystack $scriptText -Pattern '(?s)\$wingetCheck = Test-ReleaseWingetManifest.*git tag -a'
    Assert-Match -Label 'WINGET README: documents the manifest prerequisite' `
        -Haystack $readmeText -Pattern 'winget manifest'

    # ── The generator that makes the manual copy unnecessary ──────────────
    # Both bump paths call it (bin/version.mjs bump and monitor-release's
    # Invoke-PostReleaseVersionBump), so a release no longer depends on someone
    # remembering to copy the previous directory.
    $generatorScript = (Resolve-Path (Join-Path $ScriptDir '..' 'new-winget-manifest.ps1')).Path
    Assert-Returns -Label 'WINGET generator: belongs to the release tooling' `
        -Actual (Test-Path -LiteralPath $generatorScript) -Expected $true

    $generatorOutput = & $generatorScript -Version '9.9.9' -RepoRoot $script:WingetTempRoot *>&1
    $generatorExit = $LASTEXITCODE
    Assert-Returns -Label 'WINGET generator: derives a forward version' -Actual $generatorExit -Expected 0

    $generated = Test-ReleaseWingetManifest -RepoRoot $script:WingetTempRoot -Version '9.9.9'
    Assert-Returns -Label 'WINGET generator: the result passes the release gate' `
        -Actual $generated.Ok -Expected $true -Description ($generated.Issues -join '; ')

    $generatedInstaller = Get-Content -LiteralPath (Join-Path $script:WingetTempRoot 'cli/browser4-launcher/installer/winget/Browser4/9.9.9/Browser4.installer.yaml') -Raw
    Assert-Match -Label 'WINGET generator: InstallerUrl names the new version' `
        -Haystack $generatedInstaller -Pattern ([regex]::Escape('releases/download/v9.9.9/Browser4-Setup-9.9.9-x64.exe'))
    Assert-Match -Label 'WINGET generator: InstallerSha256 is left at zeros for release.yml to stamp' `
        -Haystack $generatedInstaller -Pattern '(?m)^\s*InstallerSha256:\s*0{64}\s*$'
    Assert-Match -Label 'WINGET generator: sources the previous stable version' `
        -Haystack ($generatorOutput -join "`n") -Pattern 'from v9\.9\.5'

    $secondRun = & $generatorScript -Version '9.9.9' -RepoRoot $script:WingetTempRoot *>&1
    Assert-Returns -Label 'WINGET generator: is idempotent' -Actual $LASTEXITCODE -Expected 0
    Assert-Match -Label 'WINGET generator: reports the existing manifest instead of rewriting' `
        -Haystack ($secondRun -join "`n") -Pattern 'already has a manifest'

    $rcRun = & $generatorScript -Version '9.9.10-rc.1' -RepoRoot $script:WingetTempRoot *>&1
    Assert-Returns -Label 'WINGET generator: prereleases need no manifest' -Actual $LASTEXITCODE -Expected 0
    Assert-Returns -Label 'WINGET generator: creates no directory for a prerelease' `
        -Actual (Test-Path -LiteralPath (Join-Path $script:WingetTempRoot 'cli/browser4-launcher/installer/winget/Browser4/9.9.10-rc.1')) `
        -Expected $false

    $emptyRoot = Join-Path ([System.IO.Path]::GetTempPath()) `
        "b4-winget-empty-$([guid]::NewGuid().ToString('N').Substring(0, 8))"
    New-Item -ItemType Directory -Path $emptyRoot -Force | Out-Null
    try {
        $noSourceRun = & $generatorScript -Version '9.9.11' -RepoRoot $emptyRoot *>&1
        Assert-Returns -Label 'WINGET generator: refuses without a previous manifest' -Actual $LASTEXITCODE -Expected 1
        Assert-Match -Label 'WINGET generator: explains the missing source' `
            -Haystack ($noSourceRun -join "`n") -Pattern 'No previous winget manifest'
    } finally {
        Remove-Item -Path $emptyRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
}
finally {
    Remove-Item -Path $script:WingetTempRoot -Recurse -Force -ErrorAction SilentlyContinue
}

# ===================================================================
# Summary
# ===================================================================
Write-Host ''
if ($script:ContentFailures -gt 0) {
    Write-Host "❌ $($script:ContentFailures) content assertion(s) failed." -ForegroundColor Red
}

# Restore the runner's environment before reporting, so a failure cannot leak
# the flags into a later test file in the same run.
foreach ($name in $script:FlagNames) {
    $saved = $script:SavedFlags[$name]
    if ([string]::IsNullOrEmpty($saved)) {
        Remove-Item -Path "env:$name" -ErrorAction SilentlyContinue
    } else {
        Set-Item -Path "env:$name" -Value $saved
    }
}

if (Get-Command Finish-TestSession -ErrorAction SilentlyContinue) {
    $sessionExit = Finish-TestSession
    if ($script:ContentFailures -gt 0 -or $sessionExit -ne 0) {
        exit 1
    }
    exit 0
} else {
    if ($script:ContentFailures -gt 0 -or $script:__FailCount -gt 0) {
        exit 1
    }
    exit 0
}
