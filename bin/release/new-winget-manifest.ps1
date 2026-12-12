#!/usr/bin/env pwsh

# ═══════════════════════════════════════════════════════════════════
# Materialize the winget manifest for a version from the previous one.
#
# Every stable release ships the Windows installer, and release.yml's
# "Stamp winget installer hash" step requires
# cli/browser4-launcher/installer/winget/Browser4/<version>/ to exist with
# PackageVersion and InstallerUrl already naming that version.  The directory
# used to be a hand-maintained copy of the previous release's files, so
# v4.17.1-v4.17.5 each needed a follow-up commit (or an aborted release)
# because the copy was forgotten.
#
# Both bump paths call this script:
#   * bin/version.mjs bump <part>          (JS bump, node -> pwsh)
#   * Invoke-PostReleaseVersionBump        (monitor-release.ps1, pure PowerShell)
#
# It copies the four manifest files of the highest existing stable version,
# rewrites PackageVersion in every file, InstallerUrl in the installer file,
# and resets InstallerSha256 to zeros (release.yml stamps the real hash).
#
# Exit codes:
#   0  manifest created, or nothing to do (prerelease / already present)
#   1  a manifest is required but cannot be derived (no previous manifest)
# ═══════════════════════════════════════════════════════════════════

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Version,
    [string]$RepoRoot,
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'

if (-not $RepoRoot) {
    $RepoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
}

$manifestFiles = @(
    'Browser4.yaml',
    'Browser4.installer.yaml',
    'Browser4.locale.en-US.yaml',
    'Browser4.locale.zh-CN.yaml'
)

# Prereleases skip the installer job in release.yml, so they need no manifest.
if ($Version -notmatch '^\d+\.\d+\.\d+$') {
    Write-Host "[winget] v$Version is a prerelease — no manifest required."
    exit 0
}

$baseRel = 'cli/browser4-launcher/installer/winget/Browser4'
$baseDir = Join-Path $RepoRoot $baseRel
$targetDir = Join-Path $baseDir $Version

if (Test-Path -LiteralPath $targetDir) {
    Write-Host "[winget] v$Version already has a manifest at $baseRel/$Version — nothing to do."
    exit 0
}

# Source = the highest stable version directory below the target.  A forward
# bump always has one (the release that just happened); a fresh clone of a
# repo whose manifests were never committed does not, and that is a hard error
# because guessing the ProductCode/InstallerSwitches is not safe.
$targetSemver = [version]$Version
$sourceDir = Get-ChildItem -LiteralPath $baseDir -Directory -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -match '^\d+\.\d+\.\d+$' } |
    Where-Object { [version]$_.Name -lt $targetSemver } |
    Sort-Object { [version]$_.Name } |
    Select-Object -Last 1

if (-not $sourceDir) {
    Write-Host "[winget] No previous winget manifest under $baseRel — cannot derive v$Version."
    Write-Host "[winget] Create $baseRel/$Version from the previous release's four files, then re-run."
    exit 1
}

$missing = @($manifestFiles | Where-Object { -not (Test-Path -LiteralPath (Join-Path $sourceDir.FullName $_)) })
if ($missing.Count -gt 0) {
    Write-Host "[winget] v$($sourceDir.Name) manifest is incomplete (missing $($missing -join ', ')) — cannot derive v$Version."
    exit 1
}

$installerUrl = "https://github.com/platonai/Browser4/releases/download/v$Version/Browser4-Setup-$Version-x64.exe"
$zeros = '0' * 64
$utf8 = [System.Text.UTF8Encoding]::new($false)

Write-Host "[winget] Deriving v$Version manifest from v$($sourceDir.Name) ..."

if (-not $DryRun) {
    $null = New-Item -ItemType Directory -Path $targetDir -Force
}

$written = [System.Collections.Generic.List[string]]::new()
foreach ($name in $manifestFiles) {
    $sourcePath = Join-Path $sourceDir.FullName $name
    $text = Get-Content -LiteralPath $sourcePath -Raw

    $text = $text -replace '(?m)^PackageVersion:\s*\S+\s*$', "PackageVersion: $Version"
    $text = $text -replace '(?m)^(\s*)InstallerUrl:\s*\S+\s*$', ('${1}InstallerUrl: ' + $installerUrl)
    $text = $text -replace '(?m)^(\s*)InstallerSha256:\s*\S+\s*$', ('${1}InstallerSha256: ' + $zeros)

    if ($DryRun) {
        Write-Host "  would write: $baseRel/$Version/$name"
    } else {
        [System.IO.File]::WriteAllText((Join-Path $targetDir $name), $text, $utf8)
        Write-Host "  wrote: $baseRel/$Version/$name"
    }
    $written.Add("$baseRel/$Version/$name")
}

if ($DryRun) {
    Write-Host "[winget] Dry run — v$Version manifest would be created."
} else {
    Write-Host "[winget] Created v$Version manifest (InstallerSha256 left at zeros; release.yml stamps it)."
}
exit 0
