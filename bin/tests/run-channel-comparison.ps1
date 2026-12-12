#!/usr/bin/env pwsh

# ═══════════════════════════════════════════════════════════════════
# CROSS-PLATFORM: This script must run on Linux, macOS, and Windows.
# - Use $IsWindows / $IsLinux / $IsMacOS for platform detection.
# - Use "($IsWindows -or $env:OS -eq 'Windows_NT')" for PS 5.1 compat.
# ═══════════════════════════════════════════════════════════════════
<#
.SYNOPSIS
    Run the same test stages twice - once per browser channel - and collect the
    Surefire reports for a side-by-side comparison.

.DESCRIPTION
    Implements the execution half of
    docs-dev/copilot/moli-vs-chrome-comparison-test-plan-2026-12-11.md:

      stage (from channel-comparison-stages.psd1)
        -> for each channel (baseline first, then candidate)
          -> for each round (1..Repeat)
            -> mvn -pl <module> -am test -Dtest=<classes> -Dbrowser.channel=<channel>
            -> copy target/surefire-reports/TEST-*.xml under <Out>/runs/...

    The two channels never share a JVM: browser.channel is a system property
    read by the Spring test server, so each channel needs its own Maven fork.
    That is why this is a double-run harness rather than a parameterized test.

    Repeat exists for the performance batch: each round is an independent Maven
    fork, and the summarizer reports both the per-round result and the median
    per-test time. Use Repeat = 1 for pure correctness runs.

    The baseline must stay green. A failing baseline makes every candidate
    difference ambiguous (product bug vs. broken environment), so this script
    stops when the baseline stage fails. Candidate failures are recorded and
    reported instead of aborting - they are the data the comparison exists for.

    MockSite is served on 127.0.0.1; moli blocks private networks by default, so
    the moli run also passes -Dmoli.block-private-networks=false.

.PARAMETER Baseline
    Channel used as the control. Default: chrome (explicit -Dbrowser.channel=chrome).

.PARAMETER Candidate
    Channel under test. Default: moli.

.PARAMETER Stage
    One or more stage names from channel-comparison-stages.psd1. Default: core.

.PARAMETER Repeat
    Number of independent Maven forks per stage per channel. Default: 1.

.PARAMETER CriticalMemoryThresholdMiB
    Value for -Dcritical.memory.threshold.MiB. The reactor plus a serial engine
    can push the test JVM heap over the default gate, which then refuses new
    drivers and fails a page visit with 1601 before the browser is tested.
    Default: 600 (the value used by the moli supplementary plan). Use 0 to keep
    the product default.

.PARAMETER KeepStaleChrome
    Skip stopping leftover Browser4 automation Chrome processes. They lock the
    default profile and contribute to the heap pressure above, so cleaning them
    is the default on Windows.

.PARAMETER ExcludedGroups
    Value for -Dsurefire.excludedGroups. Default: ManualOnly,RequiresAI.
    Unlike the root pom default this deliberately keeps E2ETest enabled (the
    comparison needs a real browser) while dropping ManualOnly and RequiresAI
    (a model or an external CLI in the loop cannot be attributed to an engine
    difference). Pass '' to use the root pom default.

.PARAMETER Out
    Output directory. Default: target/comparison/<yyyyMMdd-HHmmss>.

.PARAMETER DryRun
    Print the Maven commands and stage plan without running them.

.EXAMPLE
    ./run-channel-comparison.ps1 -Stage smoke -DryRun

.EXAMPLE
    ./run-channel-comparison.ps1 -Stage core -Repeat 1

.EXAMPLE
    ./run-channel-comparison.ps1 -Stage core,interaction -Repeat 5
#>
[CmdletBinding()]
param(
    [string] $Baseline = 'chrome',
    [string] $Candidate = 'moli',
    [string[]] $Stage = @('core'),
    [int] $Repeat = 1,
    [int] $CriticalMemoryThresholdMiB = 600,
    [string] $Out = '',
    [string] $ExcludedGroups = 'ManualOnly,RequiresAI',
    [switch] $KeepStaleChrome,
    [switch] $DryRun
)

$ErrorActionPreference = 'Stop'
$RepoRoot = git rev-parse --show-toplevel
Push-Location $RepoRoot

function Write-StageBanner([string] $Text) {
    Write-Host ''
    Write-Host ('=' * 78)
    Write-Host $Text
    Write-Host ('=' * 78)
}

function Get-ToolVersion([string] $Command, [string[]] $VersionArgs) {
    $tool = Get-Command $Command -ErrorAction SilentlyContinue
    if (-not $tool) { return $null }
    try {
        $output = & $tool.Source @VersionArgs 2>&1 | Select-Object -First 1
        return ($output -as [string])
    } catch {
        return $null
    }
}

function Get-ChromeFileVersion {
    if (-not ($IsWindows -or $env:OS -eq 'Windows_NT')) { return $null }
    $candidates = @(
        (Join-Path $env:ProgramFiles 'Google\Chrome\Application\chrome.exe'),
        (Join-Path ${env:ProgramFiles(x86)} 'Google\Chrome\Application\chrome.exe'),
        (Join-Path $env:LOCALAPPDATA 'Google\Chrome\Application\chrome.exe')
    )
    foreach ($path in $candidates) {
        if ($path -and (Test-Path $path)) {
            return (Get-Item $path).VersionInfo.ProductVersion
        }
    }
    return $null
}

function Clear-StaleAutomationChrome {
    if (-not ($IsWindows -or $env:OS -eq 'Windows_NT')) { return }
    $stale = @(Get-CimInstance Win32_Process -Filter "Name='chrome.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.CommandLine -match '\.browser4|PULSAR' })
    if ($stale.Count -eq 0) { return }
    Write-Host "Stopping $($stale.Count) leftover Browser4 automation Chrome process(es); they lock the default profile and starve the test JVM of memory."
    foreach ($process in $stale) {
        Stop-Process -Id $process.ProcessId -Force -ErrorAction SilentlyContinue
    }
    Start-Sleep -Seconds 2
}

function Clear-SurefireReports([string] $ModuleDir) {
    $reports = Join-Path (Join-Path $RepoRoot $ModuleDir) 'target/surefire-reports'
    if (Test-Path $reports) {
        Remove-Item -Path $reports -Recurse -Force -ErrorAction SilentlyContinue
    }
}

function Copy-SurefireReports([string] $ModuleDir, [string] $Destination) {
    $reports = Join-Path (Join-Path $RepoRoot $ModuleDir) 'target/surefire-reports'
    if (-not (Test-Path $reports)) {
        return [pscustomobject]@{ Count = 0; Failed = 0 }
    }
    if (Test-Path $Destination) {
        Remove-Item -Path $Destination -Recurse -Force -ErrorAction SilentlyContinue
    }
    New-Item -ItemType Directory -Force -Path $Destination | Out-Null

    $files = @(Get-ChildItem -Path $reports -Filter 'TEST-*.xml' -ErrorAction SilentlyContinue)
    $failed = 0
    foreach ($file in $files) {
        Copy-Item $file.FullName -Destination $Destination -Force
        try {
            $doc = New-Object System.Xml.XmlDocument
            $doc.Load($file.FullName)
            # Count nodes rather than the root attributes: this works for both a
            # <testsuite> and a <testsuites> root and cannot silently read '' as 0.
            $failed += $doc.SelectNodes('//failure').Count + $doc.SelectNodes('//error').Count
        } catch {
            Write-Warning "Unreadable Surefire report: $($file.FullName)"
        }
    }
    return [pscustomobject]@{ Count = $files.Count; Failed = $failed }
}

try {
    $mvnCmd = if ($IsWindows -or $env:OS -eq 'Windows_NT') {
        (Join-Path $RepoRoot 'mvnw.cmd')
    } else {
        (Join-Path $RepoRoot 'mvnw')
    }

    $cataloguePath = Join-Path $PSScriptRoot 'channel-comparison-stages.psd1'
    if (-not (Test-Path $cataloguePath)) {
        throw "Stage catalogue not found: $cataloguePath"
    }
    $catalogue = Import-PowerShellDataFile -Path $cataloguePath

    # `pwsh -File script.ps1 -Stage core,interaction` binds the whole "core,interaction"
    # text as one value under -File, so split on commas as well as accepting an array.
    $Stage = @($Stage | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ })

    $unknown = @($Stage | Where-Object { -not $catalogue.ContainsKey($_) })
    if ($unknown.Count -gt 0) {
        throw "Unknown stage(s): $($unknown -join ', '). Known stages: $($catalogue.Keys -join ', ')"
    }
    if ($Repeat -lt 1) {
        throw "-Repeat must be >= 1 (got $Repeat)"
    }

    if (-not $DryRun -and $Candidate -eq 'moli' -and -not (Get-Command moli -ErrorAction SilentlyContinue)) {
        throw "moli binary not found on PATH. Install it (bin/install-non-chromium-browsers.ps1 -Only Moli) or set 'moli.path'."
    }

    if ([string]::IsNullOrWhiteSpace($Out)) {
        $Out = Join-Path $RepoRoot ('target/comparison/' + (Get-Date -Format 'yyyyMMdd-HHmmss'))
    } elseif (-not [System.IO.Path]::IsPathRooted($Out)) {
        $Out = Join-Path $RepoRoot $Out
    }
    $Out = [System.IO.Path]::GetFullPath($Out)
    New-Item -ItemType Directory -Force -Path $Out | Out-Null

    $channels = @($Baseline, $Candidate)
    $startedAt = Get-Date
    $runs = New-Object System.Collections.Generic.List[object]

    Write-Host "Comparison run: $Out"
    Write-Host "Baseline: $Baseline  Candidate: $Candidate  Repeats: $Repeat"
    Write-Host "Stages: $($Stage -join ', ')"

    if (-not $DryRun -and -not $KeepStaleChrome) {
        Clear-StaleAutomationChrome
    }

    foreach ($channel in $channels) {
        foreach ($stageName in $Stage) {
            $stageDef = $catalogue[$stageName]
            for ($round = 1; $round -le $Repeat; $round++) {
                foreach ($suite in $stageDef.Suites) {
                    $mvnArgs = @(
                        '-B'
                        '-pl', $suite.Module
                        '-am'
                        'test'
                        "-Dtest=$($suite.Tests -join ',')"
                        '-Dsurefire.failIfNoSpecifiedTests=false'
                        '-Djacoco.check.skip=true'
                        "-Dbrowser.channel=$channel"
                    )
                    if (-not [string]::IsNullOrWhiteSpace($ExcludedGroups)) {
                        $mvnArgs += "-Dsurefire.excludedGroups=$ExcludedGroups"
                    }
                    if ($suite.RestTests) {
                        $mvnArgs += '-DrunRestTests=true'
                    }
                    # A serial engine plus a 15-module reactor leaves the test JVM under
                    # heap pressure; the default critical-memory gate then refuses new
                    # drivers and a page visit fails with 1601 instead of testing the
                    # browser. 600 MiB is the value used by the moli supplementary plan.
                    if ($CriticalMemoryThresholdMiB -gt 0) {
                        $mvnArgs += "-Dcritical.memory.threshold.MiB=$CriticalMemoryThresholdMiB"
                    }
                    if ($channel -eq 'moli') {
                        $mvnArgs += '-Dmoli.block-private-networks=false'
                    }

                    Write-StageBanner "[$channel] stage=$stageName round=$round/$Repeat module=$($suite.Module)"
                    Write-Host ($mvnCmd + ' ' + ($mvnArgs -join ' '))

                    $moduleSlug = $suite.Module -replace '[\\/]', '__'
                    $reportDir = Join-Path $Out ("runs/{0}/{1}/round-{2:D2}/{3}" -f $channel, $stageName, $round, $moduleSlug)

                    if ($DryRun) {
                        $runs.Add([ordered]@{
                                channel         = $channel
                                stage           = $stageName
                                round           = $round
                                module          = $suite.Module
                                tests           = @($suite.Tests)
                                exitCode        = $null
                                durationSeconds = $null
                                reportDir       = $null
                                dryRun          = $true
                            })
                        continue
                    }

                    $runStarted = Get-Date
                    Clear-SurefireReports -ModuleDir $suite.Module
                    & $mvnCmd @mvnArgs
                    $exitCode = $LASTEXITCODE
                    $durationSeconds = [math]::Round(((Get-Date) - $runStarted).TotalSeconds, 1)
                    $reportStats = Copy-SurefireReports -ModuleDir $suite.Module -Destination $reportDir

                    $runs.Add([ordered]@{
                            channel         = $channel
                            stage           = $stageName
                            round           = $round
                            module          = $suite.Module
                            tests           = @($suite.Tests)
                            exitCode        = $exitCode
                            durationSeconds = $durationSeconds
                            reportCount     = $reportStats.Count
                            failedTests     = $reportStats.Failed
                            reportDir       = $reportDir
                            dryRun          = $false
                        })

                    # The wrapper's exit code cannot be trusted on its own: a killed
                    # Maven JVM has been observed to leave a zero behind while the
                    # Surefire forks keep running. The reports are the evidence.
                    $broken = ($reportStats.Count -eq 0) -or ($reportStats.Failed -gt 0)
                    if ($broken) {
                        $reason = if ($reportStats.Count -eq 0) {
                            'no Surefire reports were produced'
                        } else {
                            "$($reportStats.Failed) failing test(s)"
                        }
                        if ($channel -eq $Baseline) {
                            throw "Baseline ($channel) failed in stage '$stageName' ($reason, exit $exitCode). A failed baseline makes every candidate difference ambiguous; fix the baseline before comparing."
                        }
                        Write-Warning "Candidate ($channel) failed in stage '$stageName' ($reason, exit $exitCode). Failure recorded, comparison continues."
                    }
                }
            }
        }
    }

    if (-not $DryRun) {
        $meta = [ordered]@{
            runId     = Split-Path -Leaf $Out
            startedAt = $startedAt.ToString('o')
            finishedAt = (Get-Date).ToString('o')
            repoRoot  = $RepoRoot
            commit    = (git rev-parse HEAD)
            baseline  = $Baseline
            candidate = $Candidate
            repeat    = $Repeat
            stages    = @($Stage)
            engine    = [ordered]@{
                moli   = Get-ToolVersion -Command 'moli' -VersionArgs @('--version')
                chrome = Get-ChromeFileVersion
                java   = Get-ToolVersion -Command 'java' -VersionArgs @('-version')
                os     = [System.Runtime.InteropServices.RuntimeInformation]::OSDescription
            }
            runs      = $runs.ToArray()
        }
        $metaPath = Join-Path $Out 'comparison-meta.json'
        $meta | ConvertTo-Json -Depth 10 | Set-Content -Path $metaPath -Encoding UTF8
        Write-Host "Wrote $metaPath"

        $summarizer = Join-Path $PSScriptRoot 'summarize-channel-comparison.ps1'
        if (Test-Path $summarizer) {
            & $summarizer -Out $Out
        } else {
            Write-Warning "Summarizer not found next to this script: $summarizer"
        }
    }

    Write-Host ''
    Write-Host "Comparison output: $Out"
} finally {
    Pop-Location
}