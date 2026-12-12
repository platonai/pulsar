#!/usr/bin/env pwsh

# ═══════════════════════════════════════════════════════════════════
# CROSS-PLATFORM: This script must run on Linux, macOS, and Windows.
# - Use $IsWindows / $IsLinux / $IsMacOS for platform detection.
# - Use "($IsWindows -or $env:OS -eq 'Windows_NT')" for PS 5.1 compat.
# ═══════════════════════════════════════════════════════════════════
<#
.SYNOPSIS
    Fair moli x Chrome timing comparison: warmup, alternating channels,
    repeated rounds, and single-page cases only.

.DESCRIPTION
    Implements docs-dev/copilot/moli-vs-chrome-fair-test-plan-2026-12-12.md.

    What makes it fair compared with the first-pass harness:

      1. Warmup rounds are discarded. The first run of a channel pays driver
         and page setup costs that never repeat.
      2. Rounds alternate chrome/moli/chrome/moli instead of running one
         channel to completion, so a machine slowdown lands on both sides.
      3. Only the `fair` stage runs: one page or one session per case. Multi-page
         crawl cases live in `throughput` because moli is clamped to one page
         while Chrome runs parallel tabs - comparing those under one number
         would measure the concurrency setting, not the engine.
      4. Timing comes from Surefire `testcase time`, which excludes Maven
         startup and compilation. Wall-clock per round is recorded separately.
      5. The environment is snapshotted (CPU, memory, power plan, leftover
         automation Chrome, backend on port 18182) before and after the run.

    Outputs, under <Out>:
      comparison-meta.json / comparison.json / comparison.md  (via summarize)
      fair-metrics.json / fair-metrics.md                     (median + P90 per case)
      fair-run.log.txt                                        (console transcript)

.PARAMETER Rounds
    Measured rounds per channel. Default: 5.

.PARAMETER Warmup
    Warmup rounds per channel, discarded from statistics. Default: 1.

.PARAMETER Stage
    Stage name from channel-comparison-stages.psd1. Default: fair. Use
    `throughput` to measure multi-page crawl separately (report only).

.PARAMETER KeepBackend
    Do not stop the Browser4 backend listening on 18182. By default it is
    stopped so its JVM and browser do not compete with the measured JVMs.

.PARAMETER KeepStaleChrome
    Do not stop leftover automation Chrome processes.

.PARAMETER DryRun
    Print the execution plan without running Maven.

.EXAMPLE
    pwsh bin/tests/run-fair-comparison.ps1 -Rounds 5 -Warmup 1
#>
[CmdletBinding()]
param(
    [int] $Rounds = 5,
    [int] $Warmup = 1,
    [string] $Stage = 'fair',
    [string] $Out = '',
    [int] $CriticalMemoryThresholdMiB = 600,
    [string] $ExcludedGroups = 'ManualOnly,RequiresAI',
    [switch] $KeepBackend,
    [switch] $KeepStaleChrome,
    [switch] $DryRun
)

$ErrorActionPreference = 'Stop'
$RepoRoot = git rev-parse --show-toplevel
$Channels = @('chrome', 'moli')
Push-Location $RepoRoot

function Write-Banner([string] $Text) {
    Write-Host ''
    Write-Host ('=' * 78)
    Write-Host $Text
    Write-Host ('=' * 78)
}

function Get-ToolVersion([string] $Command, [string[]] $VersionArgs) {
    $tool = Get-Command $Command -ErrorAction SilentlyContinue
    if (-not $tool) { return $null }
    try { return ((& $tool.Source @VersionArgs 2>&1 | Select-Object -First 1) -as [string]) } catch { return $null }
}

function Get-ChromeFileVersion {
    if (-not ($IsWindows -or $env:OS -eq 'Windows_NT')) { return $null }
    $candidates = @(
        (Join-Path $env:ProgramFiles 'Google\Chrome\Application\chrome.exe'),
        (Join-Path ${env:ProgramFiles(x86)} 'Google\Chrome\Application\chrome.exe'),
        (Join-Path $env:LOCALAPPDATA 'Google\Chrome\Application\chrome.exe')
    )
    foreach ($path in $candidates) {
        if ($path -and (Test-Path $path)) { return (Get-Item $path).VersionInfo.ProductVersion }
    }
    return $null
}

function Get-StaleAutomationChrome {
    if (-not ($IsWindows -or $env:OS -eq 'Windows_NT')) { return @() }
    return @(Get-CimInstance Win32_Process -Filter "Name='chrome.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.CommandLine -match '\.browser4|PULSAR' })
}

function Clear-StaleAutomationChrome {
    $stale = @(Get-StaleAutomationChrome)
    if ($stale.Count -eq 0) { return }
    Write-Host "Stopping $($stale.Count) leftover Browser4 automation Chrome process(es)."
    foreach ($process in $stale) { Stop-Process -Id $process.ProcessId -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Seconds 2
}

function Stop-BackendOnPort([int] $Port) {
    if (-not ($IsWindows -or $env:OS -eq 'Windows_NT')) { return $false }
    $listeners = @(Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue)
    if ($listeners.Count -eq 0) { return $false }
    foreach ($listener in $listeners) {
        Write-Host "Stopping Browser4 backend on port $Port (pid $($listener.OwningProcess))."
        Stop-Process -Id $listener.OwningProcess -Force -ErrorAction SilentlyContinue
    }
    Start-Sleep -Seconds 2
    return $true
}

function Get-EnvironmentSnapshot {
    $snapshot = [ordered]@{ takenAt = (Get-Date).ToString('o') }
    $snapshot.staleAutomationChrome = @(Get-StaleAutomationChrome).Count
    if ($IsWindows -or $env:OS -eq 'Windows_NT') {
        $os = Get-CimInstance Win32_OperatingSystem
        $cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
        $snapshot.os = $os.Caption
        $snapshot.cpu = $cpu.Name
        $snapshot.logicalProcessors = $cpu.NumberOfLogicalProcessors
        $snapshot.totalMemoryMiB = [math]::Round($os.TotalVisibleMemorySize / 1024)
        $snapshot.freeMemoryMiB = [math]::Round($os.FreePhysicalMemory / 1024)
        $snapshot.powerPlan = ((powercfg /getactivescheme 2>$null | Out-String).Trim())
        $snapshot.backendPort18182 = [bool](Get-NetTCPConnection -LocalPort 18182 -State Listen -ErrorAction SilentlyContinue)
    } else {
        $snapshot.os = [System.Runtime.InteropServices.RuntimeInformation]::OSDescription
    }
    return $snapshot
}

function Clear-SurefireReports([string] $ModuleDir) {
    $reports = Join-Path (Join-Path $RepoRoot $ModuleDir) 'target/surefire-reports'
    if (Test-Path $reports) { Remove-Item -Path $reports -Recurse -Force -ErrorAction SilentlyContinue }
}

function Copy-SurefireReports([string] $ModuleDir, [string] $Destination) {
    $reports = Join-Path (Join-Path $RepoRoot $ModuleDir) 'target/surefire-reports'
    if (-not (Test-Path $reports)) { return [pscustomobject]@{ Count = 0; Failed = 0 } }
    if (Test-Path $Destination) { Remove-Item -Path $Destination -Recurse -Force -ErrorAction SilentlyContinue }
    New-Item -ItemType Directory -Force -Path $Destination | Out-Null
    $files = @(Get-ChildItem -Path $reports -Filter 'TEST-*.xml' -ErrorAction SilentlyContinue)
    $failed = 0
    foreach ($file in $files) {
        Copy-Item $file.FullName -Destination $Destination -Force
        try {
            $doc = New-Object System.Xml.XmlDocument
            $doc.Load($file.FullName)
            $failed += $doc.SelectNodes('//failure').Count + $doc.SelectNodes('//error').Count
        } catch { Write-Warning "Unreadable Surefire report: $($file.FullName)" }
    }
    return [pscustomobject]@{ Count = $files.Count; Failed = $failed }
}

function Get-Percentile([double[]] $Values, [double] $Percentile) {
    $sorted = @($Values | Where-Object { $null -ne $_ } | Sort-Object)
    if ($sorted.Count -eq 0) { return $null }
    if ($sorted.Count -eq 1) { return $sorted[0] }
    $index = [int][math]::Ceiling($Percentile / 100.0 * $sorted.Count) - 1
    if ($index -lt 0) { $index = 0 }
    if ($index -ge $sorted.Count) { $index = $sorted.Count - 1 }
    return [math]::Round($sorted[$index], 3)
}

function Get-Median([double[]] $Values) {
    $sorted = @($Values | Where-Object { $null -ne $_ } | Sort-Object)
    if ($sorted.Count -eq 0) { return $null }
    $mid = [int][math]::Floor($sorted.Count / 2)
    if ($sorted.Count % 2 -eq 1) { return [math]::Round($sorted[$mid], 3) }
    return [math]::Round((($sorted[$mid - 1] + $sorted[$mid]) / 2), 3)
}

try {
    $mvnCmd = if ($IsWindows -or $env:OS -eq 'Windows_NT') { Join-Path $RepoRoot 'mvnw.cmd' } else { Join-Path $RepoRoot 'mvnw' }
    $catalogue = Import-PowerShellDataFile -Path (Join-Path $PSScriptRoot 'channel-comparison-stages.psd1')
    if (-not $catalogue.ContainsKey($Stage)) {
        throw "Unknown stage '$Stage'. Known stages: $($catalogue.Keys -join ', ')"
    }
    if ($Rounds -lt 1) { throw "-Rounds must be >= 1" }
    if ($Warmup -lt 0) { throw "-Warmup must be >= 0" }

    if (-not $DryRun -and -not (Get-Command moli -ErrorAction SilentlyContinue)) {
        throw "moli binary not found on PATH. Install it (bin/install-non-chromium-browsers.ps1 -Only Moli) or set 'moli.path'."
    }

    if ([string]::IsNullOrWhiteSpace($Out)) {
        $Out = Join-Path $RepoRoot ('target/comparison/fair-' + (Get-Date -Format 'yyyyMMdd-HHmmss'))
    } elseif (-not [System.IO.Path]::IsPathRooted($Out)) {
        $Out = Join-Path $RepoRoot $Out
    }
    $Out = [System.IO.Path]::GetFullPath($Out)
    New-Item -ItemType Directory -Force -Path $Out | Out-Null

    $transcript = Join-Path $Out 'fair-run.log.txt'
    $startedAt = Get-Date
    $runs = New-Object System.Collections.Generic.List[object]
    $stageDef = $catalogue[$Stage]
    $suite = $stageDef.Suites[0]

    Write-Host "Fair comparison: $Out"
    Write-Host "Stage: $Stage - $($stageDef.Description)"
    Write-Host "Warmup: $Warmup round(s) per channel, discarded. Measured rounds: $Rounds (alternating $($Channels -join ' / '))."
    Write-Host "Tests: $($suite.Tests -join ', ')"

    $before = if ($DryRun) { $null } else { Get-EnvironmentSnapshot }
    if (-not $DryRun) {
        if (-not $KeepStaleChrome) { Clear-StaleAutomationChrome }
        if (-not $KeepBackend) { [void](Stop-BackendOnPort 18182) }
        Clear-SurefireReports -ModuleDir $suite.Module
    }
    $after = if ($DryRun) { $null } else { Get-EnvironmentSnapshot }

    $roundPlan = New-Object System.Collections.Generic.List[object]
    for ($warm = 1; $warm -le $Warmup; $warm++) {
        foreach ($channel in $Channels) {
            $roundPlan.Add([ordered]@{ phase = 'warmup'; channel = $channel; round = $warm })
        }
    }
    for ($round = 1; $round -le $Rounds; $round++) {
        foreach ($channel in $Channels) {
            $roundPlan.Add([ordered]@{ phase = 'measure'; channel = $channel; round = $round })
        }
    }

    foreach ($plan in $roundPlan) {
        $phase = $plan.phase
        $channel = $plan.channel
        $round = $plan.round
        $label = if ($phase -eq 'warmup') { "warmup $round/$Warmup" } else { "round $round/$Rounds" }

        $mvnArgs = @(
            '-B'
            '-nsu'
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
        if ($suite.RestTests) { $mvnArgs += '-DrunRestTests=true' }
        if ($CriticalMemoryThresholdMiB -gt 0) {
            $mvnArgs += "-Dcritical.memory.threshold.MiB=$CriticalMemoryThresholdMiB"
        }
        if ($channel -eq 'moli') { $mvnArgs += '-Dmoli.block-private-networks=false' }

        Write-Banner "[$channel] $label (stage=$Stage)"
        Write-Host ($mvnCmd + ' ' + ($mvnArgs -join ' '))

        if ($DryRun) {
            $runs.Add([ordered]@{
                    channel = $channel; stage = $Stage; phase = $phase; round = $round
                    module = $suite.Module; tests = @($suite.Tests); exitCode = $null
                    durationSeconds = $null; reportCount = $null; failedTests = $null
                    reportDir = $null; dryRun = $true
                })
            continue
        }

        $moduleSlug = $suite.Module -replace '[\\/]', '__'
        $reportDir = Join-Path $Out ("runs/{0}/{1}/round-{2:D2}/{3}" -f $channel, $Stage, $(if ($phase -eq 'warmup') { 0 } else { $round }), $moduleSlug)

        $runStarted = Get-Date
        Clear-SurefireReports -ModuleDir $suite.Module
        & $mvnCmd @mvnArgs
        $exitCode = $LASTEXITCODE
        $durationSeconds = [math]::Round(((Get-Date) - $runStarted).TotalSeconds, 1)

        if ($phase -eq 'measure') {
            $reportStats = Copy-SurefireReports -ModuleDir $suite.Module -Destination $reportDir
        } else {
            # Warmup reports are deliberately not copied: summarize must not see them.
            $reportStats = [pscustomobject]@{ Count = 0; Failed = 0 }
            $raw = Join-Path (Join-Path $RepoRoot $suite.Module) 'target/surefire-reports'
            if (Test-Path $raw) {
                $files = @(Get-ChildItem $raw -Filter 'TEST-*.xml' -ErrorAction SilentlyContinue)
                $failed = 0
                foreach ($file in $files) {
                    try {
                        $doc = New-Object System.Xml.XmlDocument
                        $doc.Load($file.FullName)
                        $failed += $doc.SelectNodes('//failure').Count + $doc.SelectNodes('//error').Count
                    } catch { }
                }
                $reportStats = [pscustomobject]@{ Count = $files.Count; Failed = $failed }
            }
        }

        $runs.Add([ordered]@{
                channel = $channel; stage = $Stage; phase = $phase; round = $round
                module = $suite.Module; tests = @($suite.Tests); exitCode = $exitCode
                durationSeconds = $durationSeconds; reportCount = $reportStats.Count
                failedTests = $reportStats.Failed; reportDir = $reportDir; dryRun = $false
            })

        $broken = ($reportStats.Count -eq 0) -or ($reportStats.Failed -gt 0)
        if ($broken) {
            $reason = if ($reportStats.Count -eq 0) { 'no Surefire reports were produced' } else { "$($reportStats.Failed) failing test(s)" }
            if ($channel -eq $Channels[0]) {
                throw "Baseline ($channel) failed in $label ($reason, exit $exitCode). A failed baseline invalidates the comparison."
            }
            Write-Warning "Candidate ($channel) failed in $label ($reason, exit $exitCode); recorded."
        }
    }

    if (-not $DryRun) {
        $meta = [ordered]@{
            runId = Split-Path -Leaf $Out
            startedAt = $startedAt.ToString('o')
            finishedAt = (Get-Date).ToString('o')
            repoRoot = $RepoRoot
            commit = (git rev-parse HEAD)
            baseline = $Channels[0]
            candidate = $Channels[1]
            repeat = $Rounds
            warmup = $Warmup
            order = 'alternating'
            stages = @($Stage)
            environment = [ordered]@{ before = $before; after = $after }
            engine = [ordered]@{
                moli = Get-ToolVersion -Command 'moli' -VersionArgs @('--version')
                chrome = Get-ChromeFileVersion
                java = Get-ToolVersion -Command 'java' -VersionArgs @('-version')
                os = [System.Runtime.InteropServices.RuntimeInformation]::OSDescription
            }
            runs = $runs.ToArray()
        }
        $metaPath = Join-Path $Out 'comparison-meta.json'
        $meta | ConvertTo-Json -Depth 12 | Set-Content -Path $metaPath -Encoding UTF8
        Write-Host "Wrote $metaPath"

        # ---- fair-metrics: per-case median / P90 / min / max ----------------
        $series = @{}
        foreach ($channel in $Channels) {
            $channelDir = Join-Path (Join-Path $Out 'runs') $channel
            if (-not (Test-Path $channelDir)) { continue }
            foreach ($stageDir in Get-ChildItem $channelDir -Directory) {
                foreach ($roundDir in Get-ChildItem $stageDir.FullName -Directory -Filter 'round-*') {
                    foreach ($moduleDir in Get-ChildItem $roundDir.FullName -Directory) {
                        foreach ($file in @(Get-ChildItem $moduleDir.FullName -Filter 'TEST-*.xml' -ErrorAction SilentlyContinue)) {
                            try {
                                $doc = New-Object System.Xml.XmlDocument
                                $doc.Load($file.FullName)
                            } catch { continue }
                            foreach ($tc in $doc.SelectNodes('//testcase')) {
                                $id = "$($tc.GetAttribute('classname'))#$($tc.GetAttribute('name'))"
                                if (-not $series.ContainsKey($id)) { $series[$id] = @{ chrome = @(); moli = @() } }
                                $time = 0.0
                                [void][double]::TryParse($tc.GetAttribute('time'), [System.Globalization.NumberStyles]::Float,
                                    [System.Globalization.CultureInfo]::InvariantCulture, [ref]$time)
                                $series[$id][$channel] = @($series[$id][$channel]) + $time
                            }
                        }
                    }
                }
            }
        }

        $metricCases = New-Object System.Collections.Generic.List[object]
        $sumMedian = @{ chrome = 0.0; moli = 0.0 }
        foreach ($id in ($series.Keys | Sort-Object)) {
            $chromeTimes = @($series[$id].chrome)
            $moliTimes = @($series[$id].moli)
            $chromeMedian = Get-Median -Values $chromeTimes
            $moliMedian = Get-Median -Values $moliTimes
            if ($null -ne $chromeMedian) { $sumMedian.chrome += $chromeMedian }
            if ($null -ne $moliMedian) { $sumMedian.moli += $moliMedian }
            $ratio = if ($null -ne $chromeMedian -and $null -ne $moliMedian -and $chromeMedian -gt 0) {
                [math]::Round($moliMedian / $chromeMedian, 3)
            } else { $null }
            $metricCases.Add([ordered]@{
                    id = $id
                    chrome = [ordered]@{
                        rounds = $chromeTimes.Count; min = Get-Percentile -Values $chromeTimes -Percentile 0
                        median = $chromeMedian; p90 = Get-Percentile -Values $chromeTimes -Percentile 90
                        max = Get-Percentile -Values $chromeTimes -Percentile 100
                    }
                    moli = [ordered]@{
                        rounds = $moliTimes.Count; min = Get-Percentile -Values $moliTimes -Percentile 0
                        median = $moliMedian; p90 = Get-Percentile -Values $moliTimes -Percentile 90
                        max = Get-Percentile -Values $moliTimes -Percentile 100
                    }
                    ratioMedian = $ratio
                })
        }

        $totals = [ordered]@{
            cases = $metricCases.Count
            chromeMedianSumSeconds = [math]::Round($sumMedian.chrome, 2)
            moliMedianSumSeconds = [math]::Round($sumMedian.moli, 2)
            moliOverChrome = if ($sumMedian.chrome -gt 0) { [math]::Round($sumMedian.moli / $sumMedian.chrome, 3) } else { $null }
            fasterMoli = @($metricCases | Where-Object { $null -ne $_.ratioMedian -and $_.ratioMedian -lt 1 }).Count
            fasterChrome = @($metricCases | Where-Object { $null -ne $_.ratioMedian -and $_.ratioMedian -gt 1 }).Count
        }
        $metrics = [ordered]@{
            runId = Split-Path -Leaf $Out
            stage = $Stage
            warmup = $Warmup
            rounds = $Rounds
            order = 'alternating'
            metric = 'surefire testcase time (seconds), warmup excluded'
            totals = $totals
            cases = $metricCases.ToArray()
        }
        $metricsPath = Join-Path $Out 'fair-metrics.json'
        $metrics | ConvertTo-Json -Depth 10 | Set-Content -Path $metricsPath -Encoding UTF8

        $md = New-Object System.Collections.Generic.List[string]
        $md.Add('# Fair comparison metrics')
        $md.Add('')
        $md.Add("Stage: ``$Stage`` | warmup: $Warmup (discarded) | measured rounds: $Rounds | order: alternating")
        $md.Add('')
        $md.Add("| Cases | Chrome median sum (s) | moli median sum (s) | moli / Chrome | moli faster | Chrome faster |")
        $md.Add('|---|---|---|---|---|---|')
        $md.Add("| $($totals.cases) | $($totals.chromeMedianSumSeconds) | $($totals.moliMedianSumSeconds) | $($totals.moliOverChrome) | $($totals.fasterMoli) | $($totals.fasterChrome) |")
        $md.Add('')
        $md.Add('| Test | Chrome median | Chrome P90 | moli median | moli P90 | moli / Chrome |')
        $md.Add('|---|---|---|---|---|---|')
        foreach ($case in @($metricCases | Sort-Object { $_.ratioMedian })) {
            $md.Add("| ``$($case.id)`` | $($case.chrome.median) | $($case.chrome.p90) | $($case.moli.median) | $($case.moli.p90) | $($case.ratioMedian) |")
        }
        $mdPath = Join-Path $Out 'fair-metrics.md'
        $md -join [Environment]::NewLine | Set-Content -Path $mdPath -Encoding UTF8
        Write-Host "Wrote $metricsPath"
        Write-Host "Wrote $mdPath"

        $summarizer = Join-Path $PSScriptRoot 'summarize-channel-comparison.ps1'
        if (Test-Path $summarizer) { & $summarizer -Out $Out } else { Write-Warning "Summarizer not found: $summarizer" }

        Write-Host ''
        Write-Host "Totals: cases=$($totals.cases) moli/chrome=$($totals.moliOverChrome) moliFaster=$($totals.fasterMoli) chromeFaster=$($totals.fasterChrome)"
    }

    Write-Host "Fair comparison output: $Out"
} finally {
    Pop-Location
}