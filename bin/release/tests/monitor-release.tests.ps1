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
    Unit tests for the workflow-failure handler functions in
    bin/release/monitor-release.ps1.

.DESCRIPTION
    Extracts Extract-MinimalErrors, New-CoworkerFailureTask,
    Invoke-PostReleaseVersionBump, Sync-MainToHead and Invoke-WorkflowFailureHandler
    via PowerShell's AST parser and tests them in isolation — no gh CLI, no
    network, no GitHub.

    Covers: error-pattern matching, deduplication, context capture,
            task-file creation, filename conventions, truncation,
            edge cases (empty input, no matches, caps), post-release version
            bumps and their return status, and the main fast-forward that keeps
            main from drifting behind the release branch.

    Run standalone:
        pwsh bin/release/tests/monitor-release.tests.ps1

    Run via runner:
        pwsh browser4-tests/tests-production/run-tests.ps1 monitor-release
#>

[CmdletBinding()]
param()

$ErrorActionPreference = 'Continue'

# -------------------------------------------------------------------
# Resolve paths
# -------------------------------------------------------------------
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$TestUtilsModule = Join-Path $ScriptDir '..\..\..\browser4-tests\tests-production\test-utils.psm1'
$MonitorScriptPath = Join-Path $ScriptDir '..\monitor-release.ps1'

# -------------------------------------------------------------------
# Load shared test utilities
# -------------------------------------------------------------------
if (Test-Path $TestUtilsModule) {
    Import-Module $TestUtilsModule -Force
    Start-TestSession -Name 'monitor-release-helpers'
    Write-TestHeader -Name 'monitor-release-helpers'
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
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $passed = ($Actual -eq $Expected) -or
              ($null -eq $Actual -and $null -eq $Expected)
    $sw.Stop()
    $exitCode = if ($passed) { 0 } else { 1 }
    $detail = if ($Description) { $Description } else { "expected=$Expected actual=$Actual" }
    if (Get-Command Register-CliResult -ErrorAction SilentlyContinue) {
        Register-CliResult -Label $Label -ExitCode $exitCode -Elapsed $sw.Elapsed
    }
    if (-not $passed) {
        Write-Host "    ❌ $Label — expected '$Expected', got '$Actual'" -ForegroundColor Red
        $script:ContentFailures++
    } else {
        Write-Host "    ✅ $Label" -ForegroundColor Green
    }
}

function Assert-ContainsString {
    param(
        [string]$Label,
        [string]$Haystack,
        [string]$Needle
    )
    $passed = $Haystack -match [regex]::Escape($Needle)
    if ($passed) {
        Write-Host "    ✅ $Label" -ForegroundColor Green
    } else {
        Write-Host "    ❌ $Label — string does not contain '$Needle'" -ForegroundColor Red
        $script:ContentFailures++
    }
    $exitCode = if ($passed) { 0 } else { 1 }
    if (Get-Command Register-CliResult -ErrorAction SilentlyContinue) {
        Register-CliResult -Label $Label -ExitCode $exitCode -Elapsed ([TimeSpan]::Zero)
    }
}

function Assert-NotNull {
    param(
        [string]$Label,
        $Value
    )
    $passed = $null -ne $Value
    if ($passed) {
        Write-Host "    ✅ $Label" -ForegroundColor Green
    } else {
        Write-Host "    ❌ $Label — value is null" -ForegroundColor Red
        $script:ContentFailures++
    }
    $exitCode = if ($passed) { 0 } else { 1 }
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
        Write-Host "    ❌ $Label — does not match pattern '$Pattern'" -ForegroundColor Red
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
# Extract function definitions from monitor-release.ps1 via AST parser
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
# Load functions
# -------------------------------------------------------------------
Write-Host "Source : $MonitorScriptPath" -ForegroundColor DarkGray

$funcText = Get-FunctionsFromScript -ScriptPath $MonitorScriptPath `
    -FunctionNames @('ConvertTo-LogLines', 'Parse-GitHubLogLine', 'Get-FailingTestNames', 'Extract-MinimalErrors', 'New-CoworkerFailureTask', 'Get-PomOwnVersionFacts', 'Set-PomOwnVersion', 'Restore-PomDependencyPin', 'Invoke-PostReleaseVersionBump', 'Sync-MainToHead', 'Select-TriggeredRun')

Invoke-Expression $funcText

Write-Host ''

# ===================================================================
# TESTS: ConvertTo-LogLines (type-stability regression)
# ===================================================================
Write-Host "━━━ ConvertTo-LogLines: returns typed string[] ━━━" -ForegroundColor Cyan

# Regression: ConvertTo-LogLines must return string[] (never Object[] or a
# scalar string). Invoke-WorkflowFailureHandler feeds its output straight into
# List[string].AddRange(), whose generic AddRange(IEnumerable[string]) overload
# cannot bind an Object[]/string — the exact crash this test guards against.
$cll = [System.Collections.Generic.List[string]]::new()

$cllMulti = ConvertTo-LogLines -RawLogs @('line1', 'line2', 'line3')
Assert-Returns -Label 'CLL multi: returns string[]' -Actual ($cllMulti -is [string[]]) -Expected $true
$cll.AddRange($cllMulti)
Assert-Returns -Label 'CLL multi: AddRange accepts result' -Actual $cll.Count -Expected 3

$cllSingle = ConvertTo-LogLines -RawLogs 'one line'
Assert-Returns -Label 'CLL single: returns string[]' -Actual ($cllSingle -is [string[]]) -Expected $true
$cll.AddRange($cllSingle)
Assert-Returns -Label 'CLL single: AddRange accepts result' -Actual $cll.Count -Expected 4

$cllNull = ConvertTo-LogLines -RawLogs $null
Assert-Returns -Label 'CLL null: returns string[]' -Actual ($cllNull -is [string[]]) -Expected $true
Assert-Returns -Label 'CLL null: empty' -Actual $cllNull.Count -Expected 0

$cllEmbedded = ConvertTo-LogLines -RawLogs @("a`nb", 'c')
Assert-Returns -Label 'CLL embedded newline: returns string[]' -Actual ($cllEmbedded -is [string[]]) -Expected $true
Assert-Returns -Label 'CLL embedded newline: splits to 3 lines' -Actual $cllEmbedded.Count -Expected 3

# ===================================================================
# TESTS: Get-FailingTestNames
# ===================================================================
Write-Host "━━━ Get-FailingTestNames: formats & dedup ━━━" -ForegroundColor Cyan

$ftLines = @(
    'test test_e2e_session_lifecycle ... FAILED',
    'test test_e2e_batch_compile_empty ... ok',
    'test result: FAILED. 10 passed; 2 failed',
    '--- FAIL: TestGoFoo',
    'test_e2e_crawl_depth => FAILED',
    'test test_e2e_session_lifecycle ... FAILED'   # duplicate
)
$ftNames = Get-FailingTestNames -LogLines $ftLines
Assert-Returns -Label 'FTN: returns string[]' -Actual ($ftNames -is [string[]]) -Expected $true
Assert-Returns -Label 'FTN: captures Rust FAILED' -Actual ($ftNames -contains 'test_e2e_session_lifecycle') -Expected $true
Assert-Returns -Label 'FTN: captures Go FAIL' -Actual ($ftNames -contains 'TestGoFoo') -Expected $true
Assert-Returns -Label 'FTN: captures e2e => FAILED' -Actual ($ftNames -contains 'test_e2e_crawl_depth') -Expected $true
Assert-Returns -Label 'FTN: dedupes (3 unique)' -Actual $ftNames.Count -Expected 3

$ftEmpty = Get-FailingTestNames -LogLines @('all ok', 'nothing failed')
Assert-Returns -Label 'FTN: empty input -> empty array' -Actual ($ftEmpty.Count -eq 0 -and $ftEmpty -is [string[]]) -Expected $true

# ===================================================================
# TESTS: Extract-MinimalErrors
# ===================================================================
Write-Host "━━━ Extract-MinimalErrors: empty / no-match ━━━" -ForegroundColor Cyan

# Empty input
$result = Extract-MinimalErrors -LogLines @()
Assert-NotNull -Label 'EME empty: returns non-null' -Value $result
Assert-ContainsString -Label 'EME empty: fallback message' -Haystack $result -Needle 'No log output to analyze'

# No error patterns in input
$cleanLogs = @(
    'Building project...',
    'Compiling module A',
    'Compiling module B',
    'Running tests...',
    'All tests passed!',
    'BUILD SUCCESSFUL'
)
$result = Extract-MinimalErrors -LogLines $cleanLogs
Assert-NotNull -Label 'EME no-match: returns non-null' -Value $result
Assert-ContainsString -Label 'EME no-match: shows fallback' -Haystack $result -Needle 'No specific error patterns or test failures matched'
Assert-ContainsString -Label 'EME no-match: includes last 40 lines' -Haystack $result -Needle 'BUILD SUCCESSFUL'

Write-Host "━━━ Extract-MinimalErrors: single error patterns ━━━" -ForegroundColor Cyan

# Rust compiler error
$rustError = @(
    '   Compiling browser4-cli v4.12.0',
    'error[E0308]: mismatched types',
    '  --> src/main.rs:42:15',
    '   |',
    '42 |     let x: String = 42;',
    '   |               ------   ^^ expected String, found integer',
    '   |               |',
    '   |               expected due to this',
    '',
    'error: could not compile `browser4-cli` due to previous error'
)
$result = Extract-MinimalErrors -LogLines $rustError
Assert-ContainsString -Label 'EME Rust: finds error[E0308]' -Haystack $result -Needle 'error[E0308]'
Assert-ContainsString -Label 'EME Rust: finds could not compile' -Haystack $result -Needle 'Could not compile'
Assert-Match -Label 'EME Rust: has block markers' -Haystack $result -Pattern '══ block \d+ ══'

# Java exception
$javaError = @(
    '[INFO] Running com.example.MyTest',
    '[ERROR] Tests run: 5, Failures: 1, Errors: 0, Skipped: 0',
    '[ERROR]   MyTest.testSomething:42 » NullPointerException',
    '[ERROR]     at com.example.MyTest.testSomething(MyTest.java:42)',
    '[INFO] BUILD FAILURE'
)
$result = Extract-MinimalErrors -LogLines $javaError
Assert-ContainsString -Label 'EME Java: finds NullPointerException' -Haystack $result -Needle 'NullPointerException'
Assert-ContainsString -Label 'EME Java: finds BUILD FAILURE' -Haystack $result -Needle 'BUILD FAILURE'
Assert-ContainsString -Label 'EME Java: finds ERROR prefix' -Haystack $result -Needle '[ERROR]'

# Exit code 1
$exitError = @(
    'Running step: Build backend',
    'Process completed with exit code 1.',
    'Error: Process completed with exit code 1.'
)
$result = Extract-MinimalErrors -LogLines $exitError
Assert-ContainsString -Label 'EME exit: finds exit code 1' -Haystack $result -Needle 'exit code 1'

# Test failures
$testFail = @(
    'test result: FAILED. 10 passed; 2 failed; 0 ignored; 0 measured',
    'test test_batch_compile_empty ... FAILED',
    'test test_fill_css_selector ... ok'
)
$result = Extract-MinimalErrors -LogLines $testFail
Assert-ContainsString -Label 'EME test: finds FAILED' -Haystack $result -Needle 'FAILED'

Write-Host "━━━ Extract-MinimalErrors: deduplication ━━━" -ForegroundColor Cyan

# Identical scattered errors (not adjacent) should be deduplicated
$scatteredErrors = @(
    'INFO: step 1',
    'ERROR: Connection refused',
    'INFO: step 2',
    'INFO: step 3',
    'ERROR: Connection refused',
    'INFO: step 4',
    'INFO: step 5',
    'ERROR: Connection refused',
    'INFO: step 6',
    'INFO: step 7'
)
$result = Extract-MinimalErrors -LogLines $scatteredErrors
# Each error match has different neighbors due to the interleaved INFO lines
$blockCount = ([regex]::Matches($result, '══ block \d+ ══')).Count
Assert-Returns -Label 'EME dedup scattered: 3 spaced errors → 3 blocks (different context)' -Actual $blockCount -Expected 3

# Adjacent identical errors: each has slightly different neighbor context
$adjacentErrors = @(
    'ERROR: Connection refused',
    'ERROR: Connection refused',
    'ERROR: Connection refused',
    'ERROR: Connection refused',
    'ERROR: Connection refused'
)
$result = Extract-MinimalErrors -LogLines $adjacentErrors
$blockCount = ([regex]::Matches($result, '══ block \d+ ══')).Count
# With 2-line context, lines 1-2 share no "before" context, line 3-5 have overlapping but distinct edges
Assert-Returns -Label 'EME dedup adjacent: 5 adjacent errors → ≤5 blocks' -Actual ($blockCount -le 5 -and $blockCount -ge 1) -Expected $true

# Slightly different errors should be separate blocks
$differentErrors = @(
    'ERROR: Connection refused on port 8080',
    'ERROR: Connection refused on port 8081',
    'ERROR: Permission denied for /etc/config'
)
$result = Extract-MinimalErrors -LogLines $differentErrors
$blockCount = ([regex]::Matches($result, '══ block \d+ ══')).Count
# Port 8080 & 8081 may merge if adjacent (context overlap), but must include Permission denied
Assert-ContainsString -Label 'EME distinct: finds Permission denied' -Haystack $result -Needle 'Permission denied'
Assert-ContainsString -Label 'EME distinct: finds Connection refused' -Haystack $result -Needle 'Connection refused'

Write-Host "━━━ Extract-MinimalErrors: context capture ━━━" -ForegroundColor Cyan

# Error appears on line 3 — context lines 1-5 should be captured
$withContext = @(
    'INFO: Starting build phase',
    'INFO: Compiling module',
    'ERROR: Build failed due to syntax error',
    'INFO: See logs for details',
    'INFO: Aborting build'
)
$result = Extract-MinimalErrors -LogLines $withContext
Assert-ContainsString -Label 'EME context: includes line before' -Haystack $result -Needle 'Compiling module'
Assert-ContainsString -Label 'EME context: includes line after' -Haystack $result -Needle 'See logs for details'

Write-Host "━━━ Extract-MinimalErrors: diverse error patterns ━━━" -ForegroundColor Cyan

# Mix of different languages/ecosystems
$diverseErrors = @(
    # Rust
    'error[E0599]: no method named `foo` found',
    '  --> src/commands.rs:100:10',
    # Maven/Java
    'Caused by: java.lang.ClassNotFoundException: com.example.Missing',
    # Shell
    'bash: line 42: mycommand: command not found',
    # Git
    'fatal: not a git repository',
    # Generic
    'Permission denied (publickey)',
    'tests failed: 3 of 10 tests failed'
)
$result = Extract-MinimalErrors -LogLines $diverseErrors
Assert-ContainsString -Label 'EME diverse: finds Rust error' -Haystack $result -Needle 'error[E0599]'
Assert-ContainsString -Label 'EME diverse: finds ClassNotFoundException' -Haystack $result -Needle 'ClassNotFoundException'
Assert-ContainsString -Label 'EME diverse: finds command not found' -Haystack $result -Needle 'command not found'
Assert-ContainsString -Label 'EME diverse: finds Permission denied' -Haystack $result -Needle 'Permission denied'
Assert-ContainsString -Label 'EME diverse: finds tests failed' -Haystack $result -Needle 'tests failed'

Write-Host "━━━ Extract-MinimalErrors: token cap ━━━" -ForegroundColor Cyan

# Generate 100 distinct error blocks (should cap at 50)
$manyErrors = [System.Collections.Generic.List[string]]::new()
for ($i = 0; $i -lt 100; $i++) {
    $manyErrors.Add("ERROR: [$i] Something went wrong in module_$i at line_$i")
}
$result = Extract-MinimalErrors -LogLines $manyErrors
$blockCount = ([regex]::Matches($result, '══ block \d+ ══')).Count
Assert-Returns -Label 'EME cap: 100 errors → capped at ≤50 blocks' -Actual ($blockCount -le 50 -and $blockCount -gt 0) -Expected $true
Assert-ContainsString -Label 'EME cap: includes truncation message' -Haystack $result -Needle 'truncated'

# ===================================================================
# TESTS: New-CoworkerFailureTask
# ===================================================================
Write-Host "━━━ New-CoworkerFailureTask: basic creation ━━━" -ForegroundColor Cyan

$tempRepoRoot = Join-Path ([System.IO.Path]::GetTempPath()) "b4-test-monitor-$([System.IO.Path]::GetRandomFileName())"
New-Item -Path $tempRepoRoot -ItemType Directory -Force | Out-Null
try {
    $taskPath = New-CoworkerFailureTask -WorkflowName 'release.yml' `
        -Tag 'v4.12.3' `
        -RunId '1234567890' `
        -Errors 'ERROR: Build failed' `
        -RepoRoot $tempRepoRoot

    Assert-NotNull -Label 'NCFT basic: returns path' -Value $taskPath
    Assert-Returns -Label 'NCFT basic: file exists' -Actual (Test-Path $taskPath) -Expected $true
    Assert-ContainsString -Label 'NCFT basic: filename has fix-' -Haystack $taskPath -Needle 'fix-'
    Assert-ContainsString -Label 'NCFT basic: filename has release' -Haystack $taskPath -Needle 'release'
    Assert-ContainsString -Label 'NCFT basic: filename has failure' -Haystack $taskPath -Needle 'failure'

    # Verify file content
    $content = Get-Content -Path $taskPath -Raw -Encoding UTF8
    Assert-ContainsString -Label 'NCFT content: Title field' -Haystack $content -Needle 'Title:'
    Assert-ContainsString -Label 'NCFT content: Description field' -Haystack $content -Needle 'Description:'
    Assert-ContainsString -Label 'NCFT content: Prompt field' -Haystack $content -Needle 'Prompt:'
    Assert-ContainsString -Label 'NCFT content: workflow name' -Haystack $content -Needle 'release.yml'
    Assert-ContainsString -Label 'NCFT content: tag' -Haystack $content -Needle 'v4.12.3'
    Assert-ContainsString -Label 'NCFT content: run ID' -Haystack $content -Needle '1234567890'
    Assert-ContainsString -Label 'NCFT content: error message' -Haystack $content -Needle 'Build failed'
    Assert-ContainsString -Label 'NCFT content: reproduce section' -Haystack $content -Needle 'Reproduce'
    Assert-ContainsString -Label 'NCFT content: instructions' -Haystack $content -Needle 'Instructions'

    # Clean up task file
    Remove-Item $taskPath -Force -ErrorAction SilentlyContinue

    Write-Host "━━━ New-CoworkerFailureTask: CI workflow ━━━" -ForegroundColor Cyan

    $taskPath = New-CoworkerFailureTask -WorkflowName 'ci.yml' `
        -Tag 'v4.12.3-ci.1' `
        -RunId '9876543210' `
        -Errors 'test result: FAILED' `
        -RepoRoot $tempRepoRoot

    Assert-ContainsString -Label 'NCFT CI: filename has ci' -Haystack $taskPath -Needle 'ci'
    $content = Get-Content -Path $taskPath -Raw -Encoding UTF8
    Assert-ContainsString -Label 'NCFT CI: workflow name in content' -Haystack $content -Needle 'ci.yml'

    Remove-Item $taskPath -Force -ErrorAction SilentlyContinue

    Write-Host "━━━ New-CoworkerFailureTask: long error truncation ━━━" -ForegroundColor Cyan

    # Generate 5000+ char error body
    $longError = 'x' * 5000
    $taskPath = New-CoworkerFailureTask -WorkflowName 'release.yml' `
        -Tag 'v4.12.3' `
        -RunId '1234567890' `
        -Errors $longError `
        -RepoRoot $tempRepoRoot

    $content = Get-Content -Path $taskPath -Raw -Encoding UTF8
    # Full content = enhanced template (~1200 chars) + truncated errors (≤4000) = ≤5200; add headroom for CI sections
    Assert-Returns -Label 'NCFT trunc: content ≤ 8000 chars' -Actual ($content.Length -le 8000) -Expected $true
    Assert-ContainsString -Label 'NCFT trunc: has truncation note' -Haystack $content -Needle 'truncated'

    Remove-Item $taskPath -Force -ErrorAction SilentlyContinue

    Write-Host "━━━ New-CoworkerFailureTask: directory auto-creation ━━━" -ForegroundColor Cyan

    # Delete the task directories to verify auto-creation
    $taskDir = Join-Path $tempRepoRoot 'coworker\tasks\main\1ready'
    if (Test-Path $taskDir) {
        Remove-Item $taskDir -Recurse -Force
    }
    Assert-Returns -Label 'NCFT dir: removed before test' -Actual (Test-Path $taskDir) -Expected $false

    $taskPath = New-CoworkerFailureTask -WorkflowName 'release.yml' `
        -Tag 'v4.12.3' `
        -RunId '1234567890' `
        -Errors 'error' `
        -RepoRoot $tempRepoRoot

    Assert-Returns -Label 'NCFT dir: file created' -Actual (Test-Path $taskPath) -Expected $true
    Assert-Returns -Label 'NCFT dir: directory auto-created' -Actual (Test-Path $taskDir) -Expected $true

    Remove-Item $taskPath -Force -ErrorAction SilentlyContinue

} finally {
    Remove-Item $tempRepoRoot -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host "━━━ New-CoworkerFailureTask: structured format ━━━" -ForegroundColor Cyan

# Verify the task content is parseable by Read-TaskContent (from coworker.ps1)
$tempRepoRoot2 = Join-Path ([System.IO.Path]::GetTempPath()) "b4-test-monitor2-$([System.IO.Path]::GetRandomFileName())"
New-Item -Path $tempRepoRoot2 -ItemType Directory -Force | Out-Null
try {
    $taskPath = New-CoworkerFailureTask -WorkflowName 'release.yml' `
        -Tag 'v4.12.3' `
        -RunId '1234567890' `
        -Errors "ERROR: Something failed`n  at line 42`n  caused by: missing semicolon" `
        -RepoRoot $tempRepoRoot2

    $raw = Get-Content -Path $taskPath -Raw -Encoding UTF8

    # Ensure it follows the structured format: Title:\nDescription:\nPrompt:
    Assert-Match -Label 'NCFT format: Title line' -Haystack $raw -Pattern '^Title:\s*.+'
    Assert-Match -Label 'NCFT format: Description line' -Haystack $raw -Pattern '(?m)^Description:\s*.+'
    Assert-Match -Label 'NCFT format: Prompt line' -Haystack $raw -Pattern '(?m)^Prompt:\s*.+'

    # Description should be on one line (not multi-line body)
    $descLine = ($raw -split "`n" | Where-Object { $_ -match '^Description:' } | Select-Object -First 1)
    Assert-NotNull -Label 'NCFT format: Description is one line' -Value $descLine

    # Prompt should contain the body
    $promptSection = ($raw -split 'Prompt: ', 2)[1]
    Assert-ContainsString -Label 'NCFT format: Prompt contains error' -Haystack $promptSection -Needle 'ERROR: Something failed'
    Assert-ContainsString -Label 'NCFT format: Prompt contains reproduce' -Haystack $promptSection -Needle 'Reproduce'
    Assert-ContainsString -Label 'NCFT format: Prompt contains instructions' -Haystack $promptSection -Needle 'Instructions'

    Remove-Item $taskPath -Force -ErrorAction SilentlyContinue
} finally {
    Remove-Item $tempRepoRoot2 -Recurse -Force -ErrorAction SilentlyContinue
}

# ===================================================================
# TESTS: Invoke-PostReleaseVersionBump
# ===================================================================
Write-Host "━━━ Invoke-PostReleaseVersionBump: setup temp git repo ━━━" -ForegroundColor Cyan

function New-BumpTestRepo {
    param([string]$VersionFileContent)
    $repo = Join-Path ([System.IO.Path]::GetTempPath()) "b4-test-bump-$([System.IO.Path]::GetRandomFileName())"
    New-Item -Path $repo -ItemType Directory -Force | Out-Null
    # Minimal version-bearing file set that mirrors the real repo layout
    New-Item -Path (Join-Path $repo 'cli\browser4-cli') -ItemType Directory -Force | Out-Null
    Set-Content -Path (Join-Path $repo 'VERSION') -Value $VersionFileContent -NoNewline -Encoding UTF8
    Set-Content -Path (Join-Path $repo 'pom.xml') -Value @'
<project>
  <version>4.13.5-SNAPSHOT</version>
  <scm><tag>v4.13.5</tag></scm>
</project>
'@ -Encoding UTF8
    Set-Content -Path (Join-Path $repo 'cli\package.json') -Value '{ "name": "browser4-cli", "version": "4.13.5" }' -Encoding UTF8
    $cargoToml = @'
[package]
name = "browser4-cli"
version = "4.13.5"
'@
    Set-Content -Path (Join-Path $repo 'cli\browser4-cli\Cargo.toml') -Value $cargoToml -Encoding UTF8
    $cargoLock = @'
[[package]]
name = "browser4-cli"
version = "4.13.5"
'@
    Set-Content -Path (Join-Path $repo 'cli\browser4-cli\Cargo.lock') -Value $cargoLock -Encoding UTF8

    git -C $repo init -q
    git -C $repo config user.email 'test@example.com'
    git -C $repo config user.name 'Test'
    git -C $repo add -A
    git -C $repo commit -qm 'initial'
    return $repo
}

$bumpRepo = New-BumpTestRepo -VersionFileContent '4.13.5-SNAPSHOT'
try {
    Write-Host "━━━ Invoke-PostReleaseVersionBump: SNAPSHOT patch bump ━━━" -ForegroundColor Cyan

    $bumpResult = Invoke-PostReleaseVersionBump -RepoRoot $bumpRepo -Remote origin -SkipPush
    Assert-Returns -Label 'Bump: -SkipPush reports local-only' -Actual $bumpResult -Expected 'local-only'

    $newVersion = (Get-Content (Join-Path $bumpRepo 'VERSION') -Raw).Trim()
    Assert-Returns -Label 'Bump: VERSION 4.13.5-SNAPSHOT -> 4.13.6-SNAPSHOT' -Actual $newVersion -Expected '4.13.6-SNAPSHOT'

    $pom = Get-Content (Join-Path $bumpRepo 'pom.xml') -Raw
    Assert-ContainsString -Label 'Bump: pom.xml version updated' -Haystack $pom -Needle '<version>4.13.6-SNAPSHOT</version>'
    Assert-ContainsString -Label 'Bump: pom.xml scm tag updated' -Haystack $pom -Needle '<tag>v4.13.6</tag>'

    $pj = Get-Content (Join-Path $bumpRepo 'cli\package.json') -Raw
    Assert-ContainsString -Label 'Bump: package.json version updated' -Haystack $pj -Needle '"version": "4.13.6"'

    $cargo = Get-Content (Join-Path $bumpRepo 'cli\browser4-cli\Cargo.toml') -Raw
    Assert-ContainsString -Label 'Bump: Cargo.toml version updated' -Haystack $cargo -Needle 'version = "4.13.6"'

    $lock = Get-Content (Join-Path $bumpRepo 'cli\browser4-cli\Cargo.lock') -Raw
    Assert-ContainsString -Label 'Bump: Cargo.lock version updated' -Haystack $lock -Needle 'version = "4.13.6"'

    $log = git -C $bumpRepo log --oneline -1
    Assert-ContainsString -Label 'Bump: commit message' -Haystack $log -Needle 'Auto-bump version to 4.13.6-SNAPSHOT'

    $status = git -C $bumpRepo status --porcelain
    Assert-Returns -Label 'Bump: working tree clean after commit' -Actual ($null -eq $status -or $status.Count -eq 0) -Expected $true} finally {
    Remove-Item $bumpRepo -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host "━━━ Invoke-PostReleaseVersionBump: locked plugin versions ━━━" -ForegroundColor Cyan

# A plugin under browser4-plugins/ owns its artifact version: it only moves
# when the plugin code changes.  The bump used to replace the version string in
# every tracked pom, so v4.17.5 -> v4.17.6 moved all 17 plugins (and every pin
# pointing at them) although none of them had changed.
$bumpRepoPlugin = New-BumpTestRepo -VersionFileContent '4.13.5-SNAPSHOT'
$pluginPomPath = Join-Path $bumpRepoPlugin 'browser4-plugins/browser4-demo/pom.xml'
$consumerPomPath = Join-Path $bumpRepoPlugin 'browser4-tests/consumer/pom.xml'
try {
    New-Item -ItemType Directory -Path (Split-Path -Parent $pluginPomPath) -Force | Out-Null
    Set-Content -LiteralPath $pluginPomPath -Value @'
<project>
    <parent>
        <groupId>ai.platon.pulsar</groupId>
        <artifactId>browser4-pdk</artifactId>
        <version>4.13.5-SNAPSHOT</version>
        <relativePath>../../browser4-pdk/pom.xml</relativePath>
    </parent>
    <artifactId>browser4-demo</artifactId>
    <!-- Locked plugin version; does not follow repo version bumps. -->
    <version>4.13.2-SNAPSHOT</version>
    <name>Browser4 Demo</name>
</project>
'@ -Encoding UTF8

    New-Item -ItemType Directory -Path (Split-Path -Parent $consumerPomPath) -Force | Out-Null
    Set-Content -LiteralPath $consumerPomPath -Value @'
<project>
    <parent>
        <groupId>ai.platon.pulsar</groupId>
        <artifactId>browser4</artifactId>
        <version>4.13.5-SNAPSHOT</version>
    </parent>
    <artifactId>consumer</artifactId>
    <dependencies>
        <dependency>
            <groupId>ai.platon.pulsar</groupId>
            <artifactId>browser4-demo</artifactId>
            <version>4.13.2-SNAPSHOT</version>
            <scope>test</scope>
        </dependency>
    </dependencies>
    <dependencyManagement>
        <dependencies>
            <dependency>
                <groupId>ai.platon.pulsar</groupId>
                <artifactId>browser4-core-sibling</artifactId>
                <version>4.13.5-SNAPSHOT</version>
            </dependency>
        </dependencies>
    </dependencyManagement>
</project>
'@ -Encoding UTF8

    git -C $bumpRepoPlugin add -A
    git -C $bumpRepoPlugin commit -qm 'seed the locked plugin fleet'

    $pluginBumpResult = Invoke-PostReleaseVersionBump -RepoRoot $bumpRepoPlugin -Remote origin -SkipPush
    Assert-Returns -Label 'Bump+plugins: still reports local-only' -Actual $pluginBumpResult -Expected 'local-only'

    $pluginPom = Get-Content -LiteralPath $pluginPomPath -Raw
    Assert-ContainsString -Label 'Bump+plugins: parent reference follows the repo version' `
        -Haystack $pluginPom -Needle '4.13.6-SNAPSHOT'
    Assert-ContainsString -Label 'Bump+plugins: the plugin keeps its own version' `
        -Haystack $pluginPom -Needle '<version>4.13.2-SNAPSHOT</version>'
    Assert-Returns -Label 'Bump+plugins: the plugin version is not bumped' `
        -Actual ($pluginPom -match '<version>4\.13\.6-SNAPSHOT</version>\s*</project>') -Expected $false

    $consumerPom = Get-Content -LiteralPath $consumerPomPath -Raw
    Assert-ContainsString -Label 'Bump+plugins: a pin on the plugin keeps the plugin version' `
        -Haystack $consumerPom -Needle '<version>4.13.2-SNAPSHOT</version>'
    Assert-ContainsString -Label 'Bump+plugins: a non-plugin pin still follows the repo version' `
        -Haystack $consumerPom -Needle '<version>4.13.6-SNAPSHOT</version>'
} finally {
    Remove-Item $bumpRepoPlugin -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host "━━━ Invoke-PostReleaseVersionBump: winget manifest ━━━" -ForegroundColor Cyan

# The bump has to materialize the next release's winget manifest:
# trigger-release.ps1 refuses to tag without it and release.yml's "Stamp winget
# installer hash" step fails ~30 minutes in, after the tag and the npm publish.
# v4.17.1-v4.17.5 each needed a hand-written manifest commit for this reason.
$bumpRepoWinget = New-BumpTestRepo -VersionFileContent '4.13.5-SNAPSHOT'
try {
    $generatorDest = Join-Path $bumpRepoWinget 'bin/release/new-winget-manifest.ps1'
    New-Item -ItemType Directory -Path (Split-Path -Parent $generatorDest) -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $ScriptDir '..' 'new-winget-manifest.ps1') -Destination $generatorDest

    $manifestDir = Join-Path $bumpRepoWinget 'cli/browser4-launcher/installer/winget/Browser4/4.13.5'
    New-Item -ItemType Directory -Path $manifestDir -Force | Out-Null
    foreach ($name in @('Browser4.yaml', 'Browser4.locale.en-US.yaml', 'Browser4.locale.zh-CN.yaml')) {
        Set-Content -LiteralPath (Join-Path $manifestDir $name) -Value 'PackageVersion: 4.13.5' -Encoding UTF8
    }
    $installerFixture = @'
PackageVersion: 4.13.5
InstallerUrl: https://github.com/platonai/Browser4/releases/download/v4.13.5/Browser4-Setup-4.13.5-x64.exe
InstallerSha256: 0000000000000000000000000000000000000000000000000000000000000000
'@
    Set-Content -LiteralPath (Join-Path $manifestDir 'Browser4.installer.yaml') -Value $installerFixture -Encoding UTF8
    git -C $bumpRepoWinget add -A
    git -C $bumpRepoWinget commit -qm 'seed the previous winget manifest'

    $wingetBumpResult = Invoke-PostReleaseVersionBump -RepoRoot $bumpRepoWinget -Remote origin -SkipPush
    Assert-Returns -Label 'Bump+winget: bump still reports local-only' -Actual $wingetBumpResult -Expected 'local-only'

    $nextManifestDir = Join-Path $bumpRepoWinget 'cli/browser4-launcher/installer/winget/Browser4/4.13.6'
    Assert-Returns -Label 'Bump+winget: next manifest is created' `
        -Actual (Test-Path -LiteralPath $nextManifestDir) -Expected $true
    if (Test-Path -LiteralPath $nextManifestDir) {
        $nextYaml = Get-Content -LiteralPath (Join-Path $nextManifestDir 'Browser4.yaml') -Raw
        Assert-ContainsString -Label 'Bump+winget: PackageVersion is the next version' `
            -Haystack $nextYaml -Needle 'PackageVersion: 4.13.6'
        $wingetStatus = @(git -C $bumpRepoWinget status --porcelain)
        Assert-Returns -Label 'Bump+winget: manifest is committed with the bump' -Actual $wingetStatus.Count -Expected 0
    }
} finally {
    Remove-Item $bumpRepoWinget -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host "━━━ Invoke-PostReleaseVersionBump: non-SNAPSHOT VERSION ━━━" -ForegroundColor Cyan

$bumpRepo2 = New-BumpTestRepo -VersionFileContent '4.13.5'
try {
    $bumpResult = Invoke-PostReleaseVersionBump -RepoRoot $bumpRepo2 -Remote origin -SkipPush
    Assert-Returns -Label 'Bump non-SNAPSHOT: reports local-only' -Actual $bumpResult -Expected 'local-only'

    $newVersion = (Get-Content (Join-Path $bumpRepo2 'VERSION') -Raw).Trim()
    Assert-Returns -Label 'Bump non-SNAPSHOT: 4.13.5 -> 4.13.6-SNAPSHOT' -Actual $newVersion -Expected '4.13.6-SNAPSHOT'
} finally {
    Remove-Item $bumpRepo2 -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host "━━━ Invoke-PostReleaseVersionBump: unparseable VERSION skipped ━━━" -ForegroundColor Cyan

$bumpRepo3 = New-BumpTestRepo -VersionFileContent 'not-a-version'
try {
    $bumpResult = Invoke-PostReleaseVersionBump -RepoRoot $bumpRepo3 -Remote origin -SkipPush
    Assert-Returns -Label 'Bump bad version: reports skipped' -Actual $bumpResult -Expected 'skipped'

    $newVersion = (Get-Content (Join-Path $bumpRepo3 'VERSION') -Raw).Trim()
    Assert-Returns -Label 'Bump bad version: VERSION untouched' -Actual $newVersion -Expected 'not-a-version'

    $commitCount = (git -C $bumpRepo3 rev-list --count HEAD)
    Assert-Returns -Label 'Bump bad version: no extra commit' -Actual $commitCount -Expected '1'
} finally {
    Remove-Item $bumpRepo3 -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host "━━━ Invoke-PostReleaseVersionBump: dirty tree skipped ━━━" -ForegroundColor Cyan

$bumpRepo4 = New-BumpTestRepo -VersionFileContent '4.13.5-SNAPSHOT'
try {
    Set-Content -Path (Join-Path $bumpRepo4 'untracked.txt') -Value 'dirty' -Encoding UTF8

    $bumpResult = Invoke-PostReleaseVersionBump -RepoRoot $bumpRepo4 -Remote origin -SkipPush
    Assert-Returns -Label 'Bump dirty tree: reports skipped' -Actual $bumpResult -Expected 'skipped'

    $newVersion = (Get-Content (Join-Path $bumpRepo4 'VERSION') -Raw).Trim()
    Assert-Returns -Label 'Bump dirty tree: VERSION untouched' -Actual $newVersion -Expected '4.13.5-SNAPSHOT'
} finally {
    Remove-Item $bumpRepo4 -Recurse -Force -ErrorAction SilentlyContinue
}

# ===================================================================
# TESTS: Sync-MainToHead (every release leaves main at the release tip)
# ===================================================================
Write-Host "━━━ Sync-MainToHead: fast-forward, idempotence, blocked ━━━" -ForegroundColor Cyan

# Regression this guards: main silently drifted weeks behind the 4.15.x release
# branch because nothing synced it after the post-release version bump. The
# release flow now pushes HEAD:main twice (before the tag and after the bump);
# this covers the post-bump one.
function New-MainSyncTestRepo {
    $root = Join-Path ([System.IO.Path]::GetTempPath()) "b4-test-mainsync-$([System.IO.Path]::GetRandomFileName())"
    New-Item -Path $root -ItemType Directory -Force | Out-Null
    $remote = Join-Path $root 'remote.git'
    git init --bare -q $remote
    $work = Join-Path $root 'work'
    git clone -q $remote $work 2>$null
    git -C $work config user.email 'test@example.com'
    git -C $work config user.name 'Test'
    Set-Content -Path (Join-Path $work 'VERSION') -Value '4.15.3-SNAPSHOT' -Encoding UTF8
    git -C $work add -A
    git -C $work commit -qm 'initial'
    git -C $work branch -M main
    git -C $work push -q -u origin main 2>$null
    return @{ Root = $root; Remote = $remote; Work = $work }
}

$syncRepo = New-MainSyncTestRepo
try {
    $work = $syncRepo.Work

    # Release branch one commit ahead of main: must fast-forward main.
    git -C $work checkout -q -b 4.15.x
    Set-Content -Path (Join-Path $work 'release.txt') -Value 'release' -Encoding UTF8
    git -C $work add -A
    git -C $work commit -qm 'release commit'

    $result = Sync-MainToHead -RepoRoot $work -Remote origin
    Assert-Returns -Label 'MS: branch ahead => synced' -Actual $result -Expected 'synced'

    $head = git -C $work rev-parse HEAD
    $remoteMain = git -C $work rev-parse origin/main
    Assert-Returns -Label 'MS: origin/main now at HEAD' -Actual ($remoteMain -eq $head) -Expected $true
    Assert-Returns -Label 'MS: release branch is still checked out' -Actual (git -C $work rev-parse --abbrev-ref HEAD) -Expected '4.15.x'

    # Idempotent: a second call is a no-op.
    $result = Sync-MainToHead -RepoRoot $work -Remote origin
    Assert-Returns -Label 'MS: already in sync => already' -Actual $result -Expected 'already'

    # main gains a commit the release branch does not have: refuse to rewrite.
    git -C $work checkout -q main
    Set-Content -Path (Join-Path $work 'main-only.txt') -Value 'main only' -Encoding UTF8
    git -C $work add -A
    git -C $work commit -qm 'main-only commit'
    git -C $work push -q origin main 2>$null
    $mainOnlySha = git -C $work rev-parse HEAD
    git -C $work checkout -q 4.15.x

    $result = Sync-MainToHead -RepoRoot $work -Remote origin
    Assert-Returns -Label 'MS: main ahead => blocked' -Actual $result -Expected 'blocked'
    $remoteMainAfter = git -C $work rev-parse origin/main
    Assert-Returns -Label 'MS: blocked sync does not rewrite main' -Actual ($remoteMainAfter -eq $mainOnlySha) -Expected $true
} finally {
    Remove-Item $syncRepo.Root -Recurse -Force -ErrorAction SilentlyContinue
}

# ===================================================================
# TESTS: Select-TriggeredRun (stale-run race regression)
# ===================================================================
Write-Host "━━━ Select-TriggeredRun: only the run this push triggered ━━━" -ForegroundColor Cyan

# Regression: re-pushing a moved tag leaves the earlier, already-completed run
# with the same headBranch, and `gh run list` returns it first.  Matching on
# headBranch alone therefore returned the STALE run, so monitor-release reported
# the old failure as the outcome of the new release and filed a duplicate
# coworker task — exactly what happened with v4.13.17 on 2026-09-10 (stale run
# 34439006612, freshly triggered run 34442693881).
$pushTime = [datetime]::Parse('2026-09-10T05:50:00Z').ToUniversalTime()

$staleRun = [pscustomobject]@{
    databaseId = 34439006612
    headBranch = 'v4.13.17'
    status     = 'completed'
    conclusion = 'failure'
    createdAt  = '2026-09-10T04:54:46Z'
    url        = 'https://example.invalid/old'
}
$newRun = [pscustomobject]@{
    databaseId = 34442693881
    headBranch = 'v4.13.17'
    status     = 'in_progress'
    conclusion = $null
    createdAt  = '2026-09-10T05:50:31Z'
    url        = 'https://example.invalid/new'
}
$baseline = @(34439006612)

$picked = Select-TriggeredRun -Runs @($staleRun, $newRun) -Tag 'v4.13.17' `
    -BaselineIds $baseline -TriggeredAfter $pushTime
Assert-Returns -Label 'STR: picks the newly triggered run' -Actual $picked.databaseId -Expected 34442693881

# The regression itself: while only the stale run is visible the selector must
# return $null (keep waiting) — never the stale run.
$waiting = Select-TriggeredRun -Runs @($staleRun) -Tag 'v4.13.17' `
    -BaselineIds $baseline -TriggeredAfter $pushTime
Assert-Returns -Label 'STR: stale run alone => $null (keep waiting)' -Actual ($null -eq $waiting) -Expected $true

# Newest of several new runs wins.
$newestRun = [pscustomobject]@{
    databaseId = 34442693999
    headBranch = 'v4.13.17'
    status     = 'queued'
    conclusion = $null
    createdAt  = '2026-09-10T05:51:02Z'
    url        = 'https://example.invalid/newest'
}
$pickedNewest = Select-TriggeredRun -Runs @($staleRun, $newestRun, $newRun) -Tag 'v4.13.17' `
    -BaselineIds $baseline -TriggeredAfter $pushTime
Assert-Returns -Label 'STR: newest new run wins' -Actual $pickedNewest.databaseId -Expected 34442693999

# A run of a different tag is never matched.
$otherTag = Select-TriggeredRun -Runs @($newRun) -Tag 'v4.13.18' `
    -BaselineIds $baseline -TriggeredAfter $pushTime
Assert-Returns -Label 'STR: different tag is ignored' -Actual ($null -eq $otherTag) -Expected $true

# Baseline lookup failed (empty): the createdAt guard still keeps the stale run out.
$noBaseline = Select-TriggeredRun -Runs @($staleRun, $newRun) -Tag 'v4.13.17' `
    -BaselineIds @() -TriggeredAfter $pushTime
Assert-Returns -Label 'STR: empty baseline + createdAt guard picks the new run' -Actual $noBaseline.databaseId -Expected 34442693881

$noBaselineStaleOnly = Select-TriggeredRun -Runs @($staleRun) -Tag 'v4.13.17' `
    -BaselineIds @() -TriggeredAfter $pushTime
Assert-Returns -Label 'STR: empty baseline still rejects the pre-push run' -Actual ($null -eq $noBaselineStaleOnly) -Expected $true

# Baseline ids may arrive as strings (gh JSON / explicit casts).
$stringBaseline = Select-TriggeredRun -Runs @($staleRun, $newRun) -Tag 'v4.13.17' `
    -BaselineIds @('34439006612') -TriggeredAfter $pushTime
Assert-Returns -Label 'STR: string baseline ids still exclude the stale run' -Actual $stringBaseline.databaseId -Expected 34442693881

# gh/ConvertFrom-Json hands createdAt over as a DateTime (not a string) — the
# real shape must behave exactly like the string form.
$dtStale = [pscustomobject]@{
    databaseId = 34439006612
    headBranch = 'v4.13.17'
    status     = 'completed'
    conclusion = 'failure'
    createdAt  = [datetime]::Parse('2026-09-10T04:54:46Z')
    url        = 'https://example.invalid/old'
}
$dtNew = [pscustomobject]@{
    databaseId = 34442693881
    headBranch = 'v4.13.17'
    status     = 'in_progress'
    conclusion = $null
    createdAt  = [datetime]::Parse('2026-09-10T05:50:31Z')
    url        = 'https://example.invalid/new'
}
$dtShaped = Select-TriggeredRun -Runs @($dtStale, $dtNew) -Tag 'v4.13.17' `
    -BaselineIds @() -TriggeredAfter $pushTime
Assert-Returns -Label 'STR: DateTime createdAt (gh shape) picks the new run' -Actual $dtShaped.databaseId -Expected 34442693881

$dtStaleOnly = Select-TriggeredRun -Runs @($dtStale) -Tag 'v4.13.17' `
    -BaselineIds @() -TriggeredAfter $pushTime
Assert-Returns -Label 'STR: DateTime createdAt (gh shape) rejects the pre-push run' -Actual ($null -eq $dtStaleOnly) -Expected $true

# Without a trigger timestamp the id baseline alone is authoritative.
$idOnly = Select-TriggeredRun -Runs @($staleRun, $newRun) -Tag 'v4.13.17' -BaselineIds $baseline
Assert-Returns -Label 'STR: id baseline alone is enough' -Actual $idOnly.databaseId -Expected 34442693881

# First ever release of a tag: nothing stale, the run appears => picked.
$firstRun = Select-TriggeredRun -Runs @($newRun) -Tag 'v4.13.17' `
    -BaselineIds @() -TriggeredAfter $pushTime
Assert-Returns -Label 'STR: first release of a tag is picked' -Actual $firstRun.databaseId -Expected 34442693881

# Edge cases: no runs / no tag must not throw.
$emptyRuns = Select-TriggeredRun -Runs @() -Tag 'v4.13.17'
Assert-Returns -Label 'STR: empty run list => $null' -Actual ($null -eq $emptyRuns) -Expected $true
$emptyTag = Select-TriggeredRun -Runs @($newRun) -Tag ''
Assert-Returns -Label 'STR: empty tag => $null' -Actual ($null -eq $emptyTag) -Expected $true
$noArgs = Select-TriggeredRun -Runs $null -Tag 'v4.13.17'
Assert-Returns -Label 'STR: null run list => $null' -Actual ($null -eq $noArgs) -Expected $true

# ===================================================================
# Summary
# ===================================================================
Write-Host ''
if ($script:ContentFailures -gt 0) {
    Write-Host "❌ $($script:ContentFailures) content assertion(s) failed." -ForegroundColor Red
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
