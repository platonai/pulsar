#!/usr/bin/env pwsh

# ═══════════════════════════════════════════════════════════════════
# CROSS-PLATFORM: This script must run on Linux, macOS, and Windows.
# - Use $IsWindows / $IsLinux / $IsMacOS for platform detection.
# - Avoid Windows-only cmdlets; keep to core PowerShell.
# ═══════════════════════════════════════════════════════════════════

<#
.SYNOPSIS
    Unit tests for the pom version checks in bin/version.mjs (`check`).

.DESCRIPTION
    Regression guard for the 2026-11-08 nightly failure on main:

        [ERROR] Failed to execute goal on project browser4-browser:
        Could not resolve dependencies ... ai.platon.pulsar:browser4-behavior-api:jar:4.16.4-SNAPSHOT
            Could not find artifact ... in Central

    `browser4-core/browser4-behavior-api` and `...-default` declared
    `<parent><version>4.16.1-SNAPSHOT</version>`, while every other pom was at
    4.16.4-SNAPSHOT: the modules were added on main, so the version bump that
    ran on the 4.16.x maintenance branch never touched them, and the merge into
    main left them behind.  Maven then built those modules as 4.16.1 and the
    sibling depending on `${project.version}` (4.16.4) could not resolve them.

    `node bin/version.mjs check` only compared the root pom's <version>, so the
    drift passed every gate and only Maven noticed — three minutes into the run.

    The fixtures below pin the behavior it must have:
      * an inherited <version> is fine when the in-repo parent matches;
      * a stale in-repo parent version FAILS, with the parent named;
      * a <version> inside <dependencies> is not the project version;
      * a pom outside the reactor (<modules>) is not checked.

    Run standalone:
        pwsh bin/tests/version-mjs.tests.ps1
#>

[CmdletBinding()]
param()

$ErrorActionPreference = 'Continue'

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot = Split-Path -Parent (Split-Path -Parent $ScriptDir)
$VersionScript = Join-Path $RepoRoot 'bin' 'version.mjs'
$ExpectedVersion = '4.16.4-SNAPSHOT'
$StaleVersion = '4.16.1-SNAPSHOT'

$script:Failures = 0

function Write-Check([string]$Name, [bool]$Ok, [string]$Detail = '') {
    if ($Ok) {
        Write-Host "  [PASS] $Name" -ForegroundColor Green
    } else {
        Write-Host "  [FAIL] $Name" -ForegroundColor Red
        if ($Detail) { Write-Host "         $Detail" -ForegroundColor DarkGray }
        $script:Failures++
    }
}

if (-not (Test-Path $VersionScript)) {
    Write-Host "FATAL: version.mjs not found at $VersionScript" -ForegroundColor Red
    exit 1
}

if (-not (Get-Command node -ErrorAction SilentlyContinue)) {
    Write-Host 'SKIP: node is not installed — bin/version.mjs cannot run.' -ForegroundColor Yellow
    exit 0
}

function New-FixturePom {
    param(
        [string]$Path,
        [string]$ArtifactId,
        [string]$ParentArtifactId,
        [string]$ParentVersion,
        [string]$OwnVersion,
        [string[]]$Modules = @(),
        [string]$DependencyVersion,
        # "artifactId@version" entries, emitted as dependencyManagement pins the
        # way the PDK BOM pins in-repo artifacts.
        [string[]]$PinnedInRepoDependency = @(),
        # Emitted as <browser4.pdk.bom.version>, the property browser4-pdk uses
        # to import its own BOM.  `mvn versions:set` never rewrites it.
        [string]$PdkBomVersion
    )

    $parent = ''
    if ($ParentArtifactId) {
        $parent = @"
    <parent>
        <groupId>ai.platon.pulsar</groupId>
        <artifactId>$ParentArtifactId</artifactId>
        <version>$ParentVersion</version>
    </parent>
"@
    }

    $ownVersionBlock = if ($OwnVersion) { "    <version>$OwnVersion</version>`n" } else { '' }

    $modulesBlock = ''
    if ($Modules.Count -gt 0) {
        $entries = ($Modules | ForEach-Object { "        <module>$_</module>" }) -join "`n"
        $modulesBlock = "    <modules>`n$entries`n    </modules>`n"
    }

    $dependencyBlock = ''
    if ($DependencyVersion) {
        $dependencyBlock = @"
    <dependencies>
        <dependency>
            <groupId>org.example</groupId>
            <artifactId>some-lib</artifactId>
            <version>$DependencyVersion</version>
        </dependency>
    </dependencies>
"@
    }

    $pinnedBlock = ''
    if ($PinnedInRepoDependency.Count -gt 0) {
        $pins = ($PinnedInRepoDependency | ForEach-Object {
            $artifact, $version = $_ -split '@', 2
            @"
            <dependency>
                <groupId>ai.platon.pulsar</groupId>
                <artifactId>$artifact</artifactId>
                <version>$version</version>
            </dependency>
"@
        }) -join "`n"
        $pinnedBlock = "    <dependencyManagement>`n        <dependencies>`n$pins`n        </dependencies>`n    </dependencyManagement>`n"
    }

    $propertiesBlock = ''
    if ($PdkBomVersion) {
        $propertiesBlock = "    <properties>`n        <browser4.pdk.bom.version>$PdkBomVersion</browser4.pdk.bom.version>`n    </properties>`n"
    }

    $content = @"
<?xml version="1.0" encoding="UTF-8"?>
<project xmlns="http://maven.apache.org/POM/4.0.0">
    <modelVersion>4.0.0</modelVersion>
$parent
    <artifactId>$ArtifactId</artifactId>
$ownVersionBlock
    <name>$ArtifactId</name>
$propertiesBlock$modulesBlock$pinnedBlock$dependencyBlock
</project>
"@

    $dir = Split-Path -Parent $Path
    if (-not (Test-Path $dir)) { New-Item -ItemType Directory -Path $dir -Force | Out-Null }
    Set-Content -Path $Path -Value $content -Encoding utf8NoBOM
}

function Invoke-VersionCheck {
    param([string]$FixtureRoot)

    return Invoke-VersionScript -FixtureRoot $FixtureRoot -Arguments @('check')
}

function Invoke-VersionScript {
    param(
        [string]$FixtureRoot,
        [string[]]$Arguments
    )

    $previous = $env:BROWSER4_VERSION_REPO_ROOT
    $env:BROWSER4_VERSION_REPO_ROOT = $FixtureRoot
    try {
        $output = & node $VersionScript @Arguments 2>&1 | ForEach-Object { "$_" }
        return [pscustomobject]@{
            ExitCode = $LASTEXITCODE
            Output   = ($output -join "`n")
        }
    } finally {
        if ($null -eq $previous) {
            Remove-Item Env:\BROWSER4_VERSION_REPO_ROOT -ErrorAction SilentlyContinue
        } else {
            $env:BROWSER4_VERSION_REPO_ROOT = $previous
        }
    }
}

$fixtureRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("b4-version-fixture-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $fixtureRoot -Force | Out-Null

try {
    Write-Host "`n=== POM fixture: $fixtureRoot ===" -ForegroundColor Cyan

    Set-Content -Path (Join-Path $fixtureRoot 'VERSION') -Value $ExpectedVersion -Encoding utf8NoBOM

    New-FixturePom -Path (Join-Path $fixtureRoot 'pom.xml') `
        -ArtifactId 'browser4' `
        -OwnVersion $ExpectedVersion `
        -Modules @('core')

    # Inherits its version from the (matching) root pom.
    New-FixturePom -Path (Join-Path $fixtureRoot 'core' 'pom.xml') `
        -ArtifactId 'browser4-core' `
        -ParentArtifactId 'browser4' `
        -ParentVersion $ExpectedVersion `
        -Modules @('leaf')

    # Inherits, carries a dependency version, and is not in any <modules> list.
    New-FixturePom -Path (Join-Path $fixtureRoot 'core' 'leaf' 'pom.xml') `
        -ArtifactId 'browser4-leaf' `
        -ParentArtifactId 'browser4' `
        -ParentVersion $ExpectedVersion `
        -DependencyVersion '1.2.3'

    # Not part of the reactor: a template/generated pom may legitimately carry
    # another version and must not fail the check.
    New-FixturePom -Path (Join-Path $fixtureRoot 'samples' 'generated' 'pom.xml') `
        -ArtifactId 'generated-sample' `
        -ParentArtifactId 'browser4' `
        -ParentVersion $StaleVersion

    $result = Invoke-VersionCheck -FixtureRoot $fixtureRoot
    Write-Check -Name 'consistent reactor passes' -Ok ($result.ExitCode -eq 0) -Detail $result.Output
    Write-Check -Name 'dependency <version> is not read as the project version' `
        -Ok (-not ($result.Output -match '1\.2\.3')) -Detail $result.Output
    Write-Check -Name 'pom outside the reactor is not checked' `
        -Ok (-not ($result.Output -match 'generated-sample')) -Detail $result.Output

    # Reproduce the nightly drift: the leaf's parent version is stale.
    New-FixturePom -Path (Join-Path $fixtureRoot 'core' 'leaf' 'pom.xml') `
        -ArtifactId 'browser4-leaf' `
        -ParentArtifactId 'browser4' `
        -ParentVersion $StaleVersion -DependencyVersion '1.2.3'

    $result = Invoke-VersionCheck -FixtureRoot $fixtureRoot
    Write-Check -Name 'stale in-repo parent version fails the check' -Ok ($result.ExitCode -ne 0) -Detail $result.Output
    Write-Check -Name 'failure names the parent and both versions' `
        -Ok (($result.Output -match "parent browser4 is $StaleVersion") -and ($result.Output -match "expected $ExpectedVersion")) `
        -Detail $result.Output

    # A pom that carries its own version must still be compared.
    New-FixturePom -Path (Join-Path $fixtureRoot 'core' 'leaf' 'pom.xml') `
        -ArtifactId 'browser4-leaf' `
        -ParentArtifactId 'browser4' `
        -ParentVersion $ExpectedVersion `
        -OwnVersion $StaleVersion

    $result = Invoke-VersionCheck -FixtureRoot $fixtureRoot
    Write-Check -Name 'own <version> mismatch fails the check' -Ok ($result.ExitCode -ne 0) -Detail $result.Output

    # The Docker-build flavor of the same drift: browser4-pdk-bom kept pinning
    # the behavior artifacts at the old version, so every plugin inheriting the
    # BOM resolved a 4.16.1 jar that does not exist.
    New-FixturePom -Path (Join-Path $fixtureRoot 'core' 'pom.xml') `
        -ArtifactId 'browser4-core' `
        -ParentArtifactId 'browser4' `
        -ParentVersion $ExpectedVersion `
        -Modules @('leaf') `
        -PinnedInRepoDependency @("browser4-leaf@$StaleVersion")

    $result = Invoke-VersionCheck -FixtureRoot $fixtureRoot
    Write-Check -Name 'stale in-repo dependency pin fails the check' -Ok ($result.ExitCode -ne 0) -Detail $result.Output
    Write-Check -Name 'failure names the pinned artifact and version' `
        -Ok ($result.Output -match "dependency pinned to browser4-leaf:$StaleVersion") `
        -Detail $result.Output

    # Reset the leaf to a consistent state, then pin its artifact at the right
    # version: the same pom must pass.
    New-FixturePom -Path (Join-Path $fixtureRoot 'core' 'leaf' 'pom.xml') `
        -ArtifactId 'browser4-leaf' `
        -ParentArtifactId 'browser4' `
        -ParentVersion $ExpectedVersion `
        -DependencyVersion '1.2.3'

    New-FixturePom -Path (Join-Path $fixtureRoot 'core' 'pom.xml') `
        -ArtifactId 'browser4-core' `
        -ParentArtifactId 'browser4' `
        -ParentVersion $ExpectedVersion `
        -Modules @('leaf') `
        -PinnedInRepoDependency @("browser4-leaf@$ExpectedVersion")

    $result = Invoke-VersionCheck -FixtureRoot $fixtureRoot
    Write-Check -Name 'in-repo pin at the project version passes' -Ok ($result.ExitCode -eq 0) -Detail $result.Output

    # The v4.17.3 release failure (2026-12-03): browser4-pdk imports its own BOM
    # through <browser4.pdk.bom.version>, and `mvn versions:set` does not rewrite
    # properties, so a bump left the pin on the previous SNAPSHOT.  Maven then
    # failed to load the whole reactor ("Non-resolvable import POM") and the
    # Docker build died after the artifact jobs — while `version.mjs check` was
    # green.  The property must therefore be checked like any other pin.
    New-FixturePom -Path (Join-Path $fixtureRoot 'pom.xml') `
        -ArtifactId 'browser4' `
        -OwnVersion $ExpectedVersion `
        -Modules @('core', 'pdk')

    New-FixturePom -Path (Join-Path $fixtureRoot 'pdk' 'pom.xml') `
        -ArtifactId 'browser4-pdk' `
        -ParentArtifactId 'browser4' `
        -ParentVersion $ExpectedVersion `
        -PdkBomVersion $StaleVersion

    $result = Invoke-VersionCheck -FixtureRoot $fixtureRoot
    Write-Check -Name 'stale <browser4.pdk.bom.version> fails the check' `
        -Ok ($result.ExitCode -ne 0) -Detail $result.Output
    Write-Check -Name 'failure names the property and both versions' `
        -Ok (($result.Output -match "property browser4\.pdk\.bom\.version is $([regex]::Escape($StaleVersion))") -and
             ($result.Output -match "expected $([regex]::Escape($ExpectedVersion))")) `
        -Detail $result.Output

    # Same pom, property at the project version: passes.
    New-FixturePom -Path (Join-Path $fixtureRoot 'pdk' 'pom.xml') `
        -ArtifactId 'browser4-pdk' `
        -ParentArtifactId 'browser4' `
        -ParentVersion $ExpectedVersion `
        -PdkBomVersion $ExpectedVersion

    $result = Invoke-VersionCheck -FixtureRoot $fixtureRoot
    Write-Check -Name '<browser4.pdk.bom.version> at the project version passes' `
        -Ok ($result.ExitCode -eq 0) -Detail $result.Output
} finally {
    Remove-Item -Recurse -Force $fixtureRoot -ErrorAction SilentlyContinue
}

# ---------------------------------------------------------------------------
# Locked plugin versions.
#
# A plugin under browser4-plugins/ that declares its own <version> ships on its
# own cadence.  The bump used to move it (and every pin on it) with the repo:
# v4.17.4 -> v4.17.6 renamed all 17 plugins although none of them had changed.
# The check must therefore accept a plugin version that differs from VERSION,
# while a pin that points at the plugin must match the *plugin's* version.
# ---------------------------------------------------------------------------
Write-Host "`n=== locked plugin versions ===" -ForegroundColor Cyan

$pluginFixtureRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("b4-version-plugin-fixture-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $pluginFixtureRoot -Force | Out-Null

try {
    Set-Content -Path (Join-Path $pluginFixtureRoot 'VERSION') -Value $ExpectedVersion -Encoding utf8NoBOM

    New-FixturePom -Path (Join-Path $pluginFixtureRoot 'pom.xml') `
        -ArtifactId 'browser4' `
        -OwnVersion $ExpectedVersion `
        -Modules @('browser4-plugins', 'tests')

    New-FixturePom -Path (Join-Path (Join-Path $pluginFixtureRoot 'browser4-plugins') 'pom.xml') `
        -ArtifactId 'browser4-plugins' `
        -ParentArtifactId 'browser4' `
        -ParentVersion $ExpectedVersion `
        -Modules @('demo')

    # The plugin pins 4.14.3 while the repo is at 4.16.4-SNAPSHOT.
    New-FixturePom -Path (Join-Path (Join-Path $pluginFixtureRoot 'browser4-plugins/demo') 'pom.xml') `
        -ArtifactId 'browser4-demo' `
        -ParentArtifactId 'browser4-plugins' `
        -ParentVersion $ExpectedVersion `
        -OwnVersion '4.14.3'

    New-FixturePom -Path (Join-Path (Join-Path $pluginFixtureRoot 'tests') 'pom.xml') `
        -ArtifactId 'browser4-tests' `
        -ParentArtifactId 'browser4' `
        -ParentVersion $ExpectedVersion `
        -PinnedInRepoDependency @('browser4-demo@4.14.3')

    $result = Invoke-VersionCheck -FixtureRoot $pluginFixtureRoot
    Write-Check -Name 'a plugin that pins its own version passes the check' `
        -Ok ($result.ExitCode -eq 0) -Detail $result.Output
    Write-Check -Name 'the check reports how many plugin versions are locked' `
        -Ok ($result.Output -match '1 locked plugin version') -Detail $result.Output

    # A pin on the plugin must follow the plugin, not VERSION.
    New-FixturePom -Path (Join-Path (Join-Path $pluginFixtureRoot 'tests') 'pom.xml') `
        -ArtifactId 'browser4-tests' `
        -ParentArtifactId 'browser4' `
        -ParentVersion $ExpectedVersion `
        -PinnedInRepoDependency @("browser4-demo@$StaleVersion")

    $result = Invoke-VersionCheck -FixtureRoot $pluginFixtureRoot
    Write-Check -Name 'a pin that drifts from the plugin version fails the check' `
        -Ok ($result.ExitCode -ne 0) -Detail $result.Output
    Write-Check -Name 'the failure names the plugin version as the expectation' `
        -Ok ($result.Output -match "browser4-demo:$([regex]::Escape($StaleVersion)) \(expected 4\.14\.3\)") `
        -Detail $result.Output
} finally {
    Remove-Item -Recurse -Force $pluginFixtureRoot -ErrorAction SilentlyContinue
}

# ---------------------------------------------------------------------------
# `release` must finalize SNAPSHOT plugin versions.
#
# A plugin whose own version is still the repo's `-SNAPSHOT` is not a released
# coordinate: keeping it pinned through `release` left a 4.17.6 reactor with
# 4.17.6-SNAPSHOT plugin jars, and the Maven build no longer resolved.  Only a
# plugin that already carries a final version may stay pinned across a release.
# ---------------------------------------------------------------------------
Write-Host "`n=== release: SNAPSHOT plugin versions are finalized ===" -ForegroundColor Cyan

$releaseFixtureRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("b4-version-release-fixture-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $releaseFixtureRoot -Force | Out-Null

try {
    Set-Content -Path (Join-Path $releaseFixtureRoot 'VERSION') -Value $ExpectedVersion -Encoding utf8NoBOM

    New-FixturePom -Path (Join-Path $releaseFixtureRoot 'pom.xml') `
        -ArtifactId 'browser4' `
        -OwnVersion $ExpectedVersion `
        -Modules @('browser4-plugins', 'browser4-pdk') `
        -PinnedInRepoDependency @("browser4-snapshot-plugin@$ExpectedVersion", 'browser4-stable-plugin@4.14.3')

    New-FixturePom -Path (Join-Path (Join-Path $releaseFixtureRoot 'browser4-plugins') 'pom.xml') `
        -ArtifactId 'browser4-plugins' `
        -ParentArtifactId 'browser4' `
        -ParentVersion $ExpectedVersion `
        -Modules @('browser4-snapshot-plugin', 'browser4-stable-plugin')

    New-FixturePom -Path (Join-Path (Join-Path $releaseFixtureRoot 'browser4-plugins/browser4-snapshot-plugin') 'pom.xml') `
        -ArtifactId 'browser4-snapshot-plugin' `
        -ParentArtifactId 'browser4-pdk' `
        -ParentVersion $ExpectedVersion `
        -OwnVersion $ExpectedVersion

    New-FixturePom -Path (Join-Path (Join-Path $releaseFixtureRoot 'browser4-plugins/browser4-stable-plugin') 'pom.xml') `
        -ArtifactId 'browser4-stable-plugin' `
        -ParentArtifactId 'browser4-pdk' `
        -ParentVersion $ExpectedVersion `
        -OwnVersion '4.14.3'

    New-FixturePom -Path (Join-Path (Join-Path $releaseFixtureRoot 'browser4-pdk') 'pom.xml') `
        -ArtifactId 'browser4-pdk' `
        -ParentArtifactId 'browser4' `
        -ParentVersion $ExpectedVersion `
        -OwnVersion $ExpectedVersion `
        -PdkBomVersion $ExpectedVersion

    # cmdRelease() always syncs the CLI track, so the fixture needs it.
    New-Item -ItemType Directory -Path (Join-Path $releaseFixtureRoot 'cli/browser4-cli') -Force | Out-Null
    $releasePackageJson = @'
{
  "name": "browser4-cli",
  "version": "4.16.4"
}
'@
    Set-Content -Path (Join-Path $releaseFixtureRoot 'cli/package.json') `
        -Value $releasePackageJson -Encoding utf8NoBOM
    $releaseCargoToml = @'
[package]
name = "browser4-cli"
version = "4.16.4"
'@
    Set-Content -Path (Join-Path $releaseFixtureRoot 'cli/browser4-cli/Cargo.toml') `
        -Value $releaseCargoToml -Encoding utf8NoBOM

    $releaseResult = Invoke-VersionScript -FixtureRoot $releaseFixtureRoot -Arguments @('release')
    Write-Check -Name 'release exits successfully on a mixed plugin fleet' `
        -Ok ($releaseResult.ExitCode -eq 0) -Detail $releaseResult.Output

    $releaseVersion = '4.16.4'

    $versionFile = (Get-Content -LiteralPath (Join-Path $releaseFixtureRoot 'VERSION') -Raw).Trim()
    Write-Check -Name 'release finalizes VERSION' `
        -Ok ($versionFile -eq $releaseVersion) -Detail "VERSION = $versionFile"

    $snapshotPluginPom = Get-Content -LiteralPath `
        (Join-Path $releaseFixtureRoot 'browser4-plugins/browser4-snapshot-plugin/pom.xml') -Raw
    Write-Check -Name 'release finalizes a SNAPSHOT plugin own version' `
        -Ok ($snapshotPluginPom -match "<version>$([regex]::Escape($releaseVersion))</version>" -and
             $snapshotPluginPom -notmatch ([regex]::Escape($ExpectedVersion))) `
        -Detail $snapshotPluginPom

    $stablePluginPom = Get-Content -LiteralPath `
        (Join-Path $releaseFixtureRoot 'browser4-plugins/browser4-stable-plugin/pom.xml') -Raw
    Write-Check -Name 'release keeps an already-final plugin version pinned' `
        -Ok ($stablePluginPom -match '<version>4\.14\.3</version>') -Detail $stablePluginPom
    Write-Check -Name 'release still moves the pinned plugin parent to the release version' `
        -Ok ($stablePluginPom -match "<version>$([regex]::Escape($releaseVersion))</version>") `
        -Detail $stablePluginPom

    $releaseRootPom = Get-Content -LiteralPath (Join-Path $releaseFixtureRoot 'pom.xml') -Raw
    Write-Check -Name 'release finalizes the pin on a SNAPSHOT plugin' `
        -Ok ($releaseRootPom -match "<artifactId>browser4-snapshot-plugin</artifactId>\s*<version>$([regex]::Escape($releaseVersion))</version>") `
        -Detail $releaseRootPom
    Write-Check -Name 'release keeps the pin on an already-final plugin' `
        -Ok ($releaseRootPom -match '<artifactId>browser4-stable-plugin</artifactId>\s*<version>4\.14\.3</version>') `
        -Detail $releaseRootPom

    $releasePdkPom = Get-Content -LiteralPath (Join-Path $releaseFixtureRoot 'browser4-pdk/pom.xml') -Raw
    Write-Check -Name 'release finalizes <browser4.pdk.bom.version>' `
        -Ok ($releasePdkPom -match "<browser4\.pdk\.bom\.version>$([regex]::Escape($releaseVersion))</browser4\.pdk\.bom\.version>") `
        -Detail $releasePdkPom

    $leftoverPoms = Get-ChildItem -LiteralPath $releaseFixtureRoot -Recurse -Filter 'pom.xml' |
        Select-String -Pattern $ExpectedVersion -SimpleMatch
    Write-Check -Name 'no pom keeps the pre-release SNAPSHOT version after release' `
        -Ok ($null -eq $leftoverPoms) -Detail (($leftoverPoms | ForEach-Object { "$($_.Path):$($_.LineNumber): $($_.Line)" }) -join "`n")

    $postReleaseCheck = Invoke-VersionScript -FixtureRoot $releaseFixtureRoot -Arguments @('check')
    Write-Check -Name 'the released tree passes the version consistency check' `
        -Ok ($postReleaseCheck.ExitCode -eq 0) -Detail $postReleaseCheck.Output

    $secondRelease = Invoke-VersionScript -FixtureRoot $releaseFixtureRoot -Arguments @('release')
    Write-Check -Name 'release is idempotent on an already-final tree' `
        -Ok ($secondRelease.ExitCode -eq 0) -Detail $secondRelease.Output
} finally {
    Remove-Item -Recurse -Force $releaseFixtureRoot -ErrorAction SilentlyContinue
}

# ---------------------------------------------------------------------------
# The post-release bump must also sync the CLI version track.
#
# `mvn versions:set` only rewrites <version> elements, and the CLI derives its
# version from VERSION minus -SNAPSHOT, so a bump that only touches the backend
# track leaves cli/package.json and cli/browser4-cli/Cargo.toml on the version
# that was just released.  `node bin/version.mjs check` (and the CI lint built
# on it) then fails right after every bump — v4.17.4 -> v4.17.5 needed a
# hand-written follow-up commit because of it.
# ---------------------------------------------------------------------------
Write-Host "`n=== bump: the CLI track is synced ===" -ForegroundColor Cyan

$versionScriptText = Get-Content -Path $VersionScript -Raw
Write-Check -Name 'bump calls the CLI sync before committing' `
    -Ok ($versionScriptText -match '(?s)setPdkBomVersionProperty\(nextSnapshot\);.*?cmdCliSync\(\s*\[\s*\]\s*\)') `
    -Detail 'cmdCliSync([]) must run after the pom updates and before the commit'

$pdkSyncCalls = ([regex]::Matches($versionScriptText, 'setPdkBomVersionProperty\(nextSnapshot\);')).Count
Write-Check -Name 'both the bump and the auto bump sync the PDK BOM pin' `
    -Ok ($pdkSyncCalls -ge 2) `
    -Detail "found $pdkSyncCalls of 2 (bump, auto)"

Write-Check -Name 'bump dry-run lists the CLI sync step' `
    -Ok ($versionScriptText -match 'Sync the CLI track') `
    -Detail 'the dry-run plan has to name the CLI files it will touch'

# ---------------------------------------------------------------------------
# The bump must also materialize the next release's winget manifest.
#
# trigger-release.ps1 refuses to tag without
# cli/browser4-launcher/installer/winget/Browser4/<version>/, and
# release.yml's "Stamp winget installer hash" step fails ~30 minutes in — after
# the tag and the npm publish.  v4.17.1-v4.17.5 each needed a hand-written
# manifest commit (or an aborted release) because the bump did not create it.
# ---------------------------------------------------------------------------
Write-Host "`n=== bump: the winget manifest is materialized ===" -ForegroundColor Cyan

Write-Check -Name 'bump calls the winget manifest generator' `
    -Ok ($versionScriptText -match 'new-winget-manifest\.ps1') `
    -Detail 'bin/release/new-winget-manifest.ps1 derives the next manifest from the previous release'

Write-Check -Name 'bump skips the winget manifest for rc bumps' `
    -Ok ($versionScriptText -match '(?s)if \(!isRcBump\) \{\s*console\.log\(""\);\s*console\.log\(.Materializing the winget manifest') `
    -Detail 'prereleases ship no installer, so the generator must be behind !isRcBump'

# ---------------------------------------------------------------------------
# Every global version rewrite must leave the locked plugin versions alone.
#
# `mvn versions:set -DprocessAllModules` (sync/bump/auto) and the blanket string
# replacement in `release` both rewrite the plugin poms and the pins that point
# at them, so each path has to snapshot and restore that state.
# ---------------------------------------------------------------------------
Write-Host "`n=== bump: locked plugin versions are preserved ===" -ForegroundColor Cyan

$restoreCalls = ([regex]::Matches($versionScriptText, 'restoreLockedPluginVersions\((lockedPluginState|releaseState)\)')).Count
Write-Check -Name 'every global rewrite restores the locked plugin versions' `
    -Ok ($restoreCalls -ge 4) `
    -Detail "found $restoreCalls of 4 (sync, release, bump, auto)"

Write-Check -Name 'release restores only the already-final locked versions' `
    -Ok ($versionScriptText -match 'restoreLockedPluginVersions\(releaseState\)') `
    -Detail 'release must call releaseLockedPluginState() before restoring; a SNAPSHOT plugin is finalized'

Write-Check -Name 'release finalizes the still-snapshot locked versions' `
    -Ok ($versionScriptText -match 'finalizeSnapshotLockedVersions\(snapshotState, version\)') `
    -Detail 'release must repair a tree that still carries a -SNAPSHOT plugin version'

Write-Check -Name 'release refuses to leave a SNAPSHOT version in the reactor' `
    -Ok ($versionScriptText -match 'assertNoSnapshotReactorVersions\(') `
    -Detail 'a release build must not mix final and -SNAPSHOT artifacts'

Write-Check -Name 'the snapshot is taken before mvn versions:set runs' `
    -Ok ($versionScriptText -match '(?s)const lockedPluginState = captureLockedPluginState\(\);.*?versions:set') `
    -Detail 'captureLockedPluginState() must run before the pom files are rewritten'

Write-Check -Name 'a plugin pom own version is rewritten in the header only' `
    -Ok ($versionScriptText -match 'POM_HEADER_END' -and $versionScriptText -match 'function setPomOwnVersion') `
    -Detail 'setPomOwnVersion must not touch parent/dependency <version> elements'

# Behavioural: the dry-run plan is what an operator reads before bumping.
# Skipped on main/master — cmdBump refuses to run there by design.
$currentBranch = (& git -C (Split-Path -Parent (Split-Path -Parent $ScriptDir)) rev-parse --abbrev-ref HEAD 2>$null)
if ($currentBranch -eq 'main' -or $currentBranch -eq 'master') {
    Write-Host "  SKIP: on '$currentBranch' — bump refuses to run there." -ForegroundColor Yellow
} else {
    $planOutput = & node $VersionScript bump patch --dry-run 2>&1 | ForEach-Object { "$_" }
    $planText = $planOutput -join "`n"
    Write-Check -Name 'bump --dry-run plan names the CLI track' `
        -Ok ($planText -match 'Sync the CLI track') -Detail $planText
    Write-Check -Name 'bump --dry-run plan names the CLI files' `
        -Ok ($planText -match 'cli/package\.json' -and $planText -match 'cli/browser4-cli/Cargo\.toml') `
        -Detail $planText
    Write-Check -Name 'bump --dry-run plan names the winget manifest' `
        -Ok ($planText -match 'winget manifest') -Detail $planText
    Write-Check -Name 'bump --dry-run plan states that locked plugin versions stay pinned' `
        -Ok ($planText -match 'locked plugin versions') -Detail $planText
}

Write-Host ''
if ($script:Failures -gt 0) {
    Write-Host "FAILED: $($script:Failures) check(s)" -ForegroundColor Red
    exit 1
}

Write-Host 'All version.mjs pom checks passed.' -ForegroundColor Green
exit 0
