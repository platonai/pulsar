#!/usr/bin/env pwsh

# ═══════════════════════════════════════════════════════════════════
# CROSS-PLATFORM: This script must run on Linux, macOS, and Windows.
# - Use $IsWindows / $IsLinux / $IsMacOS for platform detection.
# - Use "($IsWindows -or $env:OS -eq 'Windows_NT')" for PS 5.1 compat.
# ═══════════════════════════════════════════════════════════════════
<#
.SYNOPSIS
    Turn the Surefire reports collected by run-channel-comparison.ps1 into a
    comparison.json and a comparison.md.

.DESCRIPTION
    Reads <Out>/comparison-meta.json and <Out>/runs/<channel>/<stage>/round-*/,
    aligns test cases by "classname#name", and emits:

      comparison.json - machine-readable rows (status, median seconds, verdict)
      comparison.md   - summary, differences and a per-test timing table

    The verdict is deliberately mechanical:
      SAME-PASS        both channels passed
      CANDIDATE-FAIL   baseline passed, candidate failed
      CANDIDATE-SKIP   baseline passed, candidate skipped/aborted
      BASELINE-FAIL    baseline failed, candidate passed (fix the baseline first)
      BOTH-FAIL        both failed (usually a product bug, not an engine gap)
      BASELINE-SKIP    the baseline itself did not run the case
      UNKNOWN          anything else

    CANDIDATE-FAIL / BOTH-FAIL are inputs to the human attribution step in
    docs-dev/copilot/moli-vs-chrome-comparison-test-plan-2026-12-11.md
    (DIFF-EXPECTED / ENGINE-GAP / PRODUCT-BUG), not final conclusions. The
    markdown report keeps an empty "Attribution" column for that step.

.PARAMETER Out
    Comparison directory produced by run-channel-comparison.ps1.

.PARAMETER Quiet
    Do not print the console summary.

.EXAMPLE
    ./summarize-channel-comparison.ps1 -Out target/comparison/20261211-101500
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string] $Out,
    [switch] $Quiet
)

$ErrorActionPreference = 'Stop'

function Get-Median([double[]] $Values) {
    $items = @($Values | Where-Object { $null -ne $_ } | Sort-Object)
    if ($items.Count -eq 0) { return $null }
    $mid = [int][math]::Floor($items.Count / 2)
    if ($items.Count % 2 -eq 1) {
        return [math]::Round($items[$mid], 3)
    }
    return [math]::Round((($items[$mid - 1] + $items[$mid]) / 2), 3)
}

function Get-AggregateStatus([string[]] $Statuses) {
    if (-not $Statuses -or $Statuses.Count -eq 0) { return 'MISSING' }
    if ($Statuses -contains 'FAIL') { return 'FAIL' }
    if ($Statuses -contains 'SKIP') { return 'SKIP' }
    return 'PASS'
}

function Get-Verdict([string] $Baseline, [string] $Candidate) {
    if ($Baseline -eq 'PASS' -and $Candidate -eq 'PASS') { return 'SAME-PASS' }
    if ($Baseline -eq 'PASS' -and $Candidate -eq 'FAIL') { return 'CANDIDATE-FAIL' }
    if ($Baseline -eq 'PASS' -and $Candidate -eq 'SKIP') { return 'CANDIDATE-SKIP' }
    if ($Baseline -eq 'FAIL' -and $Candidate -eq 'PASS') { return 'BASELINE-FAIL' }
    if ($Baseline -eq 'FAIL' -and $Candidate -eq 'FAIL') { return 'BOTH-FAIL' }
    if ($Baseline -eq 'SKIP') { return 'BASELINE-SKIP' }
    return 'UNKNOWN'
}

function Read-SurefireReport([string] $Path, [string] $Channel, [string] $Stage, [hashtable] $Target) {
    try {
        $doc = New-Object System.Xml.XmlDocument
        $doc.Load($Path)
    } catch {
        Write-Warning "Unreadable Surefire report, skipped: $Path ($($_.Exception.Message))"
        return
    }

    $caseNodes = $doc.SelectNodes('//testcase')
    foreach ($caseNode in $caseNodes) {
        $classname = $caseNode.GetAttribute('classname')
        $name = $caseNode.GetAttribute('name')
        if ([string]::IsNullOrWhiteSpace($classname) -and [string]::IsNullOrWhiteSpace($name)) {
            continue
        }

        $status = 'PASS'
        if ($caseNode.SelectSingleNode('failure') -or $caseNode.SelectSingleNode('error')) {
            $status = 'FAIL'
        } elseif ($caseNode.SelectSingleNode('skipped')) {
            $status = 'SKIP'
        }

        $time = 0.0
        [void][double]::TryParse($caseNode.GetAttribute('time'), [System.Globalization.NumberStyles]::Float,
            [System.Globalization.CultureInfo]::InvariantCulture, [ref]$time)

        $id = "$classname#$name"
        $key = "$Stage|$id"
        if (-not $Target.ContainsKey($key)) {
            $Target[$key] = @{
                stage     = $Stage
                id        = $id
                classname = $classname
                name      = $name
                statuses  = New-Object System.Collections.Generic.List[string]
                times     = New-Object System.Collections.Generic.List[double]
                evidence  = New-Object System.Collections.Generic.List[string]
            }
        }

        $entry = $Target[$key]
        $entry.statuses.Add($status)
        $entry.times.Add($time)
        $entry.evidence.Add($Path)
    }
}

try {
    $outDir = [System.IO.Path]::GetFullPath($Out)
    $metaPath = Join-Path $outDir 'comparison-meta.json'
    if (-not (Test-Path $metaPath)) {
        throw "comparison-meta.json not found in $outDir. Run run-channel-comparison.ps1 first."
    }
    $meta = Get-Content -Path $metaPath -Raw -Encoding UTF8 | ConvertFrom-Json

    $baseline = [string]$meta.baseline
    $candidate = [string]$meta.candidate
    $stages = @($meta.stages)

    $perChannel = @{
        $baseline  = @{}
        $candidate = @{}
    }

    $runsRoot = Join-Path $outDir 'runs'
    if (-not (Test-Path $runsRoot)) {
        throw "runs/ not found in $outDir; no Surefire reports were collected."
    }

    foreach ($channel in @($baseline, $candidate)) {
        $channelDir = Join-Path $runsRoot $channel
        if (-not (Test-Path $channelDir)) { continue }
        foreach ($stageDir in Get-ChildItem -Path $channelDir -Directory) {
            $stage = $stageDir.Name
            foreach ($roundDir in Get-ChildItem -Path $stageDir.FullName -Directory -Filter 'round-*') {
                foreach ($moduleDir in Get-ChildItem -Path $roundDir.FullName -Directory) {
                    $reports = @(Get-ChildItem -Path $moduleDir.FullName -Filter 'TEST-*.xml' -ErrorAction SilentlyContinue)
                    foreach ($report in $reports) {
                        Read-SurefireReport -Path $report.FullName -Channel $channel -Stage $stage -Target $perChannel[$channel]
                    }
                }
            }
        }
    }

    $rows = New-Object System.Collections.Generic.List[object]
    $summary = [ordered]@{
        total          = 0
        samePass       = 0
        candidateFail  = 0
        candidateSkip  = 0
        baselineFail   = 0
        bothFail       = 0
        baselineSkip   = 0
        unknown        = 0
    }

    foreach ($stage in $stages) {
        $keys = @()
        $keys += $perChannel[$baseline].Keys
        $keys += $perChannel[$candidate].Keys
        $stageKeys = @($keys | Where-Object { $_ -like "$stage|*" } | Sort-Object -Unique)

        foreach ($key in $stageKeys) {
            $baseEntry = $perChannel[$baseline][$key]
            $candEntry = $perChannel[$candidate][$key]

            $baseStatus = if ($baseEntry) { Get-AggregateStatus -Statuses $baseEntry.statuses.ToArray() } else { 'MISSING' }
            $candStatus = if ($candEntry) { Get-AggregateStatus -Statuses $candEntry.statuses.ToArray() } else { 'MISSING' }

            $sample = if ($baseEntry) { $baseEntry } else { $candEntry }
            $baseMedian = if ($baseEntry) { Get-Median -Values $baseEntry.times.ToArray() } else { $null }
            $candMedian = if ($candEntry) { Get-Median -Values $candEntry.times.ToArray() } else { $null }
            $ratio = $null
            if ($null -ne $baseMedian -and $null -ne $candMedian -and $baseMedian -gt 0) {
                $ratio = [math]::Round($candMedian / $baseMedian, 2)
            }

            $verdict = Get-Verdict -Baseline $baseStatus -Candidate $candStatus
            switch ($verdict) {
                'SAME-PASS' { $summary.samePass++ }
                'CANDIDATE-FAIL' { $summary.candidateFail++ }
                'CANDIDATE-SKIP' { $summary.candidateSkip++ }
                'BASELINE-FAIL' { $summary.baselineFail++ }
                'BOTH-FAIL' { $summary.bothFail++ }
                'BASELINE-SKIP' { $summary.baselineSkip++ }
                default { $summary.unknown++ }
            }
            $summary.total++

            $evidence = @()
            if ($baseEntry) { $evidence += @($baseEntry.evidence | Select-Object -Unique) }
            if ($candEntry) { $evidence += @($candEntry.evidence | Select-Object -Unique) }

            $rows.Add([ordered]@{
                    stage           = $stage
                    id              = $sample.id
                    classname       = $sample.classname
                    name            = $sample.name
                    baselineStatus  = $baseStatus
                    candidateStatus = $candStatus
                    baselineSeconds = $baseMedian
                    candidateSeconds = $candMedian
                    ratio           = $ratio
                    verdict         = $verdict
                    attribution     = 'pending'
                    evidence        = @($evidence | ForEach-Object { $_.Substring($outDir.Length).TrimStart('\', '/') })
                })
        }
    }

    $json = [ordered]@{
        meta    = $meta
        summary = $summary
        cases   = $rows.ToArray()
    }
    $jsonPath = Join-Path $outDir 'comparison.json'
    $json | ConvertTo-Json -Depth 12 | Set-Content -Path $jsonPath -Encoding UTF8

    # ---- markdown ---------------------------------------------------------
    $md = New-Object System.Collections.Generic.List[string]
    $md.Add('# Channel comparison report')
    $md.Add('')
    $md.Add('| Field | Value |')
    $md.Add('|---|---|')
    $md.Add("| Run | $($meta.runId) |")
    $md.Add("| Baseline | $baseline |")
    $md.Add("| Candidate | $candidate |")
    $md.Add("| Stages | $($stages -join ', ') |")
    $md.Add("| Repeats | $($meta.repeat) |")
    $md.Add("| Commit | $($meta.commit) |")
    $md.Add("| moli | $($meta.engine.moli) |")
    $md.Add("| Chrome | $($meta.engine.chrome) |")
    $md.Add("| Started | $($meta.startedAt) |")
    $md.Add('')
    $md.Add('## Summary')
    $md.Add('')
    $md.Add('| Verdict | Count |')
    $md.Add('|---|---|')
    $md.Add("| total | $($summary.total) |")
    $md.Add("| SAME-PASS | $($summary.samePass) |")
    $md.Add("| CANDIDATE-FAIL | $($summary.candidateFail) |")
    $md.Add("| CANDIDATE-SKIP | $($summary.candidateSkip) |")
    $md.Add("| BASELINE-FAIL | $($summary.baselineFail) |")
    $md.Add("| BOTH-FAIL | $($summary.bothFail) |")
    $md.Add("| BASELINE-SKIP | $($summary.baselineSkip) |")
    $md.Add("| UNKNOWN | $($summary.unknown) |")
    $md.Add('')

    $differences = @($rows | Where-Object { $_.verdict -ne 'SAME-PASS' })
    $md.Add('## Differences')
    $md.Add('')
    if ($differences.Count -eq 0) {
        $md.Add('None: every aligned test case passed on both channels.')
    } else {
        $md.Add('| Stage | Test | Baseline | Candidate | Baseline s | Candidate s | Ratio | Verdict | Attribution | Evidence |')
        $md.Add('|---|---|---|---|---|---|---|---|---|---|')
        foreach ($row in $differences) {
            $md.Add("| $($row.stage) | ``$($row.id)`` | $($row.baselineStatus) | $($row.candidateStatus) | $($row.baselineSeconds) | $($row.candidateSeconds) | $($row.ratio) | $($row.verdict) | $($row.attribution) | $(@($row.evidence) -join '<br>') |")
        }
    }
    $md.Add('')

    $md.Add('## Timing')
    $md.Add('')
    $md.Add('Median seconds per test case (all rounds). Ratio = candidate / baseline; below 1 means the candidate is faster.')
    $md.Add('')
    $md.Add('| Stage | Test | Baseline s | Candidate s | Ratio |')
    $md.Add('|---|---|---|---|---|')
    foreach ($row in @($rows | Sort-Object stage, classname, name)) {
        $md.Add("| $($row.stage) | ``$($row.id)`` | $($row.baselineSeconds) | $($row.candidateSeconds) | $($row.ratio) |")
    }
    $md.Add('')

    $md.Add('## Runs')
    $md.Add('')
    $md.Add('| Channel | Stage | Round | Module | Exit | Seconds | Reports |')
    $md.Add('|---|---|---|---|---|---|---|')
    foreach ($run in @($meta.runs)) {
        $md.Add("| $($run.channel) | $($run.stage) | $($run.round) | $($run.module) | $($run.exitCode) | $($run.durationSeconds) | $($run.reportCount) |")
    }
    $md.Add('')

    $mdPath = Join-Path $outDir 'comparison.md'
    $md -join [Environment]::NewLine | Set-Content -Path $mdPath -Encoding UTF8

    if (-not $Quiet) {
        Write-Host ''
        Write-Host "Comparison summary: total=$($summary.total) same-pass=$($summary.samePass) candidate-fail=$($summary.candidateFail) candidate-skip=$($summary.candidateSkip) baseline-fail=$($summary.baselineFail) both-fail=$($summary.bothFail)"
        Write-Host "Wrote $jsonPath"
        Write-Host "Wrote $mdPath"
    }
} catch {
    Write-Error $_
    exit 1
}