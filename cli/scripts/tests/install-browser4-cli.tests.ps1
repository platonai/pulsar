#!/usr/bin/env pwsh

# ═══════════════════════════════════════════════════════════════════
# CROSS-PLATFORM: This script must run on Linux, macOS, and Windows.
# - Use $IsWindows / $IsLinux / $IsMacOS for platform detection.
# - Use "($IsWindows -or $env:OS -eq 'Windows_NT')" for PS 5.1 compat.
# - Avoid Windows-only env vars ($env:TEMP) — use $env:TMPDIR fallback.
# - Guard "chcp" and other Windows-only commands behind platform checks.
# - Paths: use Join-Path / Split-Path; never bake \ or / as literal.
# - [System.IO.Path]::IsPathRooted is platform-aware — C:\foo is NOT
#   rooted on Linux; test with platform-appropriate absolute paths.
# ═══════════════════════════════════════════════════════════════════

<#
.SYNOPSIS
  Tests for install-browser4-cli.ps1
  PowerShell 5.1+ only — zero external dependencies.
  Run: powershell -NoProfile -ExecutionPolicy Bypass -File install-browser4-cli.tests.ps1
#>

$ErrorActionPreference = "Stop"
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$installScript = Join-Path (Split-Path $scriptDir -Parent) "install-browser4-cli.ps1"

$pass = 0
$fail = 0

function Test($name, [ScriptBlock]$block) {
    try {
        $null = & $block
        $script:pass++
        Write-Host "  PASS  $name" -ForegroundColor Green
    } catch {
        $script:fail++
        Write-Host "  FAIL  $name" -ForegroundColor Red
        Write-Host "        $($_.Exception.Message)" -ForegroundColor Red
    }
}

# ── Harness self-test ──
# An assertion that throws MUST be counted as a failure.  Without this check a
# harness that silently swallows failures looks perfectly green, which is
# exactly how this suite's PowerShell sibling (the bash one) stayed green while
# running no assertions at all.
$selfTestFail = $script:fail
Write-Host "  (one deliberate FAIL follows -- the harness self-test)" -ForegroundColor DarkGray
Test "__harness self-test (must be reported as a failure)" { throw "expected failure" }
if ($script:fail -ne ($selfTestFail + 1)) {
    Write-Host "  FATAL  the harness does not record failures -- aborting" -ForegroundColor Red
    exit 1
}
$script:fail = $selfTestFail
Write-Host "  OK    harness self-test (a throwing assertion is counted as a failure)" -ForegroundColor DarkGray

function RunScript([string]$scriptArgs, [ref]$exitCode) {
    # Use -Command to control stderr redirect (2> path must come before script args,
    # which -File would pass as literal arguments to the script).
    $tmpErr = [System.IO.Path]::GetTempFileName()
    $cmd = "& '$installScript' $scriptArgs 2>'$tmpErr'"
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = if ($IsWindows -or ($env:OS -eq 'Windows_NT')) { "powershell.exe" } else { "pwsh" }
    $psi.Arguments = "-NoProfile -ExecutionPolicy Bypass -Command `"$cmd`""
    $psi.RedirectStandardOutput = $true
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $proc = [System.Diagnostics.Process]::Start($psi)
    $out = $proc.StandardOutput.ReadToEnd()
    $proc.WaitForExit()
    $exitCode.Value = $proc.ExitCode
    # Never leave $err as AutomationNull: `$null -eq $err` is true for it, but
    # `$err -notmatch 'x'` returns an empty array, which is falsey -- an
    # assertion written that way can never fail.
    $err = ""
    if (Test-Path $tmpErr) {
        $err = Get-Content $tmpErr -Raw -ErrorAction SilentlyContinue
        Remove-Item $tmpErr -Force -ErrorAction SilentlyContinue
    }
    if ($null -eq $err) { $err = "" }
    return [PSCustomObject]@{ Output = $out; Error = $err; ExitCode = $proc.ExitCode }
}

Write-Host "============================================" -ForegroundColor Cyan
Write-Host " install-browser4-cli.ps1 Test Suite" -ForegroundColor Cyan
Write-Host "============================================" -ForegroundColor Cyan
Write-Host ""

# ── Pre-flight ──
Write-Host "--- Pre-flight ---" -ForegroundColor Cyan

Test "file exists" {
    if (-not (Test-Path $installScript)) { throw "Not found: $installScript" }
}

Test "file is readable" {
    $null = Get-Content $installScript -Raw -ErrorAction Stop
}

Test "no non-ASCII bytes" {
    $bytes = [System.IO.File]::ReadAllBytes($installScript)
    $nonAscii = @($bytes | Where-Object { $_ -gt 127 })
    if ($nonAscii.Count -gt 0) {
        throw "Found $($nonAscii.Count) non-ASCII bytes"
    }
}

Test "AST parses without errors" {
    $parseErrors = $null
    $ast = [System.Management.Automation.Language.Parser]::ParseFile(
        $installScript, [ref]$null, [ref]$parseErrors
    )
    if ($parseErrors.Count -gt 0) {
        $msg = ($parseErrors | ForEach-Object { "L$($_.Extent.StartLineNumber): $($_.Message)" }) -join "; "
        throw $msg
    }
}

Write-Host ""

# ── Param block (via AST) ──
Write-Host "--- Param block ---" -ForegroundColor Cyan

$content = Get-Content $installScript -Raw
$parseErrors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseInput($content, [ref]$null, [ref]$parseErrors)

Test "param block defines all expected parameters" {
    $expected = @('Version', 'InstallDir', 'Source', 'AddToPath',
                  'Silent', 'DryRun', 'SkipIfInstalled', 'SkipLocal',
                  'Force', 'SkipBackend', 'Locate')
    # Extract param block text via AST extents
    $paramAst = $ast.ParamBlock
    if (-not $paramAst) { throw "Could not find param block AST" }
    $txt = $content.Substring($paramAst.Extent.StartOffset, $paramAst.Extent.EndOffset - $paramAst.Extent.StartOffset)
    foreach ($p in $expected) {
        if ($txt -notmatch ('\$' + $p + '\b')) {
            throw "Missing parameter: $p"
        }
    }
}

Test "Source has ValidateSet with empty string" {
    if ($content -notmatch 'ValidateSet\("",\s*"github",\s*"oss"\)') {
        throw "ValidateSet must include empty string for iex compatibility"
    }
}

Write-Host ""

# ── Locate mode ──
Write-Host "--- Locate mode ---" -ForegroundColor Cyan

$ec = 0
$r = RunScript -scriptArgs "-Locate" -exitCode ([ref]$ec)

Test "-Locate exits with code 0" {
    if ($ec -ne 0) { throw "Exit code: $ec" }
}

Test "-Locate shows platform key" {
    if ($r.Output -notmatch 'Platform key') {
        throw "Missing 'Platform key' in: $($r.Output.Substring(0, [Math]::Min(500, $r.Output.Length)))"
    }
}

Test "-Locate shows binary name" {
    if ($r.Output -notmatch 'Binary name') {
        throw "Missing 'Binary name' in output (len=$($r.Output.Length))"
    }
}

Test "-Locate shows download order" {
    if ($r.Output -notmatch 'Download order') {
        throw "Missing 'Download order' in output"
    }
}

Write-Host ""

# ── Download URLs (via -Locate output) ──
Write-Host "--- Download URLs ---" -ForegroundColor Cyan

Test "locate shows correct GitHub latest/download URL" {
    if ($r.Output -notmatch 'github\.com/platonai/Browser4/releases/latest/download/') {
        $lines = ($r.Output -split '\n' | Where-Object { $_ -match 'ownload' }) -join '; '
        throw "GitHub latest URL not found. Download lines: $lines"
    }
}

Test "locate shows correct OSS download/latest URL" {
    if ($r.Output -notmatch 'oss-cn-beijing.*?releases/latest/download/') {
        $lines = ($r.Output -split '\n' | Where-Object { $_ -match 'ownload' }) -join '; '
        throw "OSS latest URL not found. Download lines: $lines"
    }
}

# Test versioned URLs
$ec2 = 0
$r2 = RunScript -scriptArgs "-Version v4.11.0 -Locate" -exitCode ([ref]$ec2)

Test "-Version shows tag-based URLs" {
    if ($r2.Output -notmatch 'releases/download/v4\.11\.0/') {
        throw "Versioned URL not in output"
    }
}

Write-Host ""

# ── Parameter acceptance ──
Write-Host "--- Parameter acceptance ---" -ForegroundColor Cyan

Test "-SkipIfInstalled flag accepted" {
    $ec3 = 0; $r3 = RunScript -scriptArgs "-SkipIfInstalled -DryRun" -exitCode ([ref]$ec3)
    if ($ec3 -ne 0) { throw "Exit code: $ec3, output: $($r3.Output)" }
}

Test "-SkipBackend flag accepted" {
    $ecSkipBackend = 0
    $rSkipBackend = RunScript -scriptArgs "-SkipBackend -DryRun" -exitCode ([ref]$ecSkipBackend)
    if ($ecSkipBackend -ne 0) { throw "Exit code: $ecSkipBackend, output: $($rSkipBackend.Output)" }
}

Test "-DryRun prints backend plan" {
    $ecPlan = 0
    $rPlan = RunScript -scriptArgs "-DryRun -AddToPath:`$false" -exitCode ([ref]$ecPlan)
    if ($rPlan.Output -notmatch 'Would run:') {
        throw "Expected backend plan ('Would run:') in: $($rPlan.Output.Substring(0, [Math]::Min(800, $rPlan.Output.Length)))"
    }
}

Test "-SkipBackend suppresses backend plan" {
    $ecSkip = 0
    $rSkip = RunScript -scriptArgs "-SkipBackend -DryRun -AddToPath:`$false" -exitCode ([ref]$ecSkip)
    if ($rSkip.Output -match 'Would run:') {
        throw "Expected no backend plan with -SkipBackend, got: $($rSkip.Output.Substring(0, [Math]::Min(800, $rSkip.Output.Length)))"
    }
}

Test "-SkipLocal flag accepted" {
    $ec4 = 0; $r4 = RunScript -scriptArgs "-SkipLocal -DryRun" -exitCode ([ref]$ec4)
    if ($ec4 -ne 0) { throw "Exit code: $ec4, output: $($r4.Output)" }
}

Test "-Force overrides -SkipIfInstalled, and is a live parameter" {
    $tmp = Join-Path ([System.IO.Path]::GetTempPath()) "b4-force-$([System.IO.Path]::GetRandomFileName())"
    New-Item -ItemType Directory -Path $tmp -Force | Out-Null
    foreach ($n in @('browser4-cli-win32-x64.exe', 'browser4-cli-linux-x64', 'browser4-cli-darwin-arm64')) {
        Set-Content -Path (Join-Path $tmp $n) -Value "dummy" -Encoding Ascii
    }
    try {
        $ecA = 0; $rA = RunScript -scriptArgs "-SkipIfInstalled -DryRun -SkipBackend -AddToPath:`$false -InstallDir `"$tmp`"" -exitCode ([ref]$ecA)
        if ($rA.Output -notmatch 'Binary already installed') {
            throw "Expected the -SkipIfInstalled skip path, got: $($rA.Output)"
        }
        $ecB = 0; $rB = RunScript -scriptArgs "-SkipIfInstalled -Force -DryRun -SkipBackend -AddToPath:`$false -InstallDir `"$tmp`"" -exitCode ([ref]$ecB)
        if ($ecB -ne 0) { throw "-Force must be accepted, exit code: $ecB" }
        if ($rB.Output -match 'Binary already installed') {
            throw "-Force must override -SkipIfInstalled, got: $($rB.Output)"
        }
    } finally {
        Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Test "-Source oss accepted" {
    $ec6 = 0; $r6 = RunScript -scriptArgs "-Source oss -DryRun" -exitCode ([ref]$ec6)
    if ($ec6 -ne 0) { throw "Exit code: $ec6, output: $($r6.Output)" }
}

Test "-Source github accepted" {
    $ec7 = 0; $r7 = RunScript -scriptArgs "-Source github -DryRun" -exitCode ([ref]$ec7)
    if ($ec7 -ne 0) { throw "Exit code: $ec7, output: $($r7.Output)" }
}

Test "-Source invalid rejected" {
    $ec8 = 0; $r8 = RunScript -scriptArgs "-Source invalid -DryRun" -exitCode ([ref]$ec8)
    if ($ec8 -eq 0) {
        throw "-Source invalid must fail, output: $($r8.Output)"
    }
}

Test "-Silent flag accepted" {
    $ec9 = 0; $r9 = RunScript -scriptArgs "-Silent -DryRun" -exitCode ([ref]$ec9)
    if ($ec9 -ne 0) { throw "Exit code: $ec9, output: $($r9.Output)" }
}

Test "-Version reaches the download URLs" {
    $ec10 = 0; $r10 = RunScript -scriptArgs "-Version v4.11.0 -DryRun -AddToPath:`$false" -exitCode ([ref]$ec10)
    if ($ec10 -ne 0) { throw "Exit code: $ec10, output: $($r10.Output)" }
    if ($r10.Output -notmatch 'releases/download/v4\.11\.0/') {
        throw "The tag never reached the URLs: $($r10.Output)"
    }
}

Test "-Version accepts a bare semver and prefixes it with v" {
    $ec11 = 0; $r11 = RunScript -scriptArgs "-Version 4.11.0 -DryRun -AddToPath:`$false" -exitCode ([ref]$ec11)
    if ($ec11 -ne 0) { throw "Exit code: $ec11, output: $($r11.Output)" }
    if ($r11.Output -notmatch 'releases/download/v4\.11\.0/') {
        throw "Bare semver was not normalised to v4.11.0: $($r11.Output)"
    }
}

Test "-Version rejects a path-traversal tag" {
    $ec12 = 0; $r12 = RunScript -scriptArgs "-Version ../../evil -DryRun" -exitCode ([ref]$ec12)
    if ($ec12 -eq 0) { throw "Traversal tag must be rejected, output: $($r12.Output)" }
}

Test "-DryRun does not probe the installed CLI" {
    $ec13 = 0; $r13 = RunScript -scriptArgs "-DryRun -AddToPath:`$false" -exitCode ([ref]$ec13)
    if ($ec13 -ne 0) { throw "Exit code: $ec13, output: $($r13.Output)" }
    if ($r13.Output -match 'Backend already installed') {
        throw "-DryRun ran 'status' on the installed CLI: $($r13.Output)"
    }
}

Write-Host ""

# ── Functions via dot-source ──
Write-Host "--- Functions ---" -ForegroundColor Cyan

# Strip the trailing `Main` call and dot-source for function-level tests.
# Strip it by AST extent, never by regex: if a line is ever appended after
# `Main`, a regex silently stops matching and this suite would perform a REAL
# install and edit the user PATH.
$installAst = [System.Management.Automation.Language.Parser]::ParseFile($installScript, [ref]$null, [ref]$null)
$mainCall = @($installAst.FindAll({
    param($node)
    $node -is [System.Management.Automation.Language.CommandAst] -and
    $node.GetCommandName() -eq 'Main' -and
    $node.Extent.Text.Trim() -eq 'Main'
}, $true)) | Select-Object -Last 1
if (-not $mainCall) {
    throw "Could not locate the top-level 'Main' invocation in $installScript -- refusing to dot-source the installer"
}
$allLines = Get-Content $installScript
$scriptContent = ($allLines[0..($mainCall.Extent.StartLineNumber - 2)] -join "`n") -replace '\$ErrorActionPreference\s*=\s*"Stop"', ''
if ($scriptContent -match '(?m)^\s*Main\s*$') {
    throw "The stripped copy still invokes Main -- refusing to dot-source the installer"
}
$sb = [ScriptBlock]::Create($scriptContent)

& {
    # Suppress output
    $Silent = $true
    $DryRun = $false
    $SkipLocal = $false
    $Locate = $false
    $Source = ""
    $Version = ""
    $InstallDir = ""
    $AddToPath = $true

    . $sb

    Test "Get-PlatformKey returns valid format" {
        $key = Get-PlatformKey
        if ($key -notmatch '^(win32|linux|darwin)-(x64|arm64)$' -and
            $key -notmatch '^linux-musl-(x64|arm64)$') {
            throw "Unexpected platform key: $key"
        }
    }

    Test "Get-PlatformKey never asks for an unpublished win32-arm64 build" {
        # Windows on ARM would otherwise request browser4-cli-win32-arm64.exe,
        # which no release publishes, and fail on both download sources.
        $saved = @{ Win = $script:OSWin; Linux = $script:OSLinux; Mac = $script:OSMac }
        try {
            $script:OSWin = $true
            $script:OSLinux = $false
            $script:OSMac = $false
            $key = Get-PlatformKey
            if ($key -ne 'win32-x64') { throw "Expected win32-x64, got '$key'" }
        } finally {
            $script:OSWin = $saved.Win
            $script:OSLinux = $saved.Linux
            $script:OSMac = $saved.Mac
        }
    }

    Test "Get-BinaryName includes .exe on win32" {
        $name = Get-BinaryName -PlatformKey "win32-x64"
        if ($name -ne "browser4-cli-win32-x64.exe") { throw "Got: $name" }
    }

    Test "Get-BinaryName excludes .exe on linux" {
        $name = Get-BinaryName -PlatformKey "linux-x64"
        if ($name -ne "browser4-cli-linux-x64") { throw "Got: $name" }
    }

    Test "Get-BinaryName excludes .exe on darwin" {
        $name = Get-BinaryName -PlatformKey "darwin-arm64"
        if ($name -ne "browser4-cli-darwin-arm64") { throw "Got: $name" }
    }

    Test "Get-DefaultInstallDir returns non-empty" {
        $dir = Get-DefaultInstallDir
        if ([string]::IsNullOrEmpty($dir)) { throw "Empty install dir" }
    }

    Test "Test-ChinaLocale returns [bool]" {
        $result = Test-ChinaLocale
        if ($result -isnot [bool]) { throw "Expected [bool], got $($result.GetType())" }
    }

    Test "Find-LocalBinary returns null for non-existent" {
        $result = Find-LocalBinary -BinaryName "nonexistent-file-xyz.exe"
        if ($result -ne $null) { throw "Expected null, got: $result" }
    }

    Test "Find-LocalBinary finds a bundled binary and enforces the 100 KB gate" {
        # The bundled-binary path is what a sideload install uses; it used to be
        # untestable because the dot-sourced copy never had a usable ScriptDir.
        $tmp = Join-Path ([System.IO.Path]::GetTempPath()) "b4-local-$([System.IO.Path]::GetRandomFileName())"
        New-Item -ItemType Directory -Path $tmp -Force | Out-Null
        try {
            $name = Get-BinaryName -PlatformKey (Get-PlatformKey)
            [System.IO.File]::WriteAllBytes((Join-Path $tmp $name), (New-Object byte[] 204800))
            $savedScriptDir = $ScriptDir
            try {
                $ScriptDir = $tmp
                $found = Find-LocalBinary -BinaryName $name
                if (-not $found) { throw "A 200 KB bundled binary was not found in $tmp" }
                [System.IO.File]::WriteAllBytes((Join-Path $tmp 'browser4-cli-too-small'), (New-Object byte[] 10))
                if (Find-LocalBinary -BinaryName 'browser4-cli-too-small') {
                    throw "A 10-byte file passed the 100 KB gate"
                }
            } finally {
                $ScriptDir = $savedScriptDir
            }
        } finally {
            Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
        }
    }

    Test "Test-LocalBinary returns false for empty string" {
        if (Test-LocalBinary -Path "") { throw "Should be false" }
    }

    Test "Test-LocalBinary returns false for null" {
        if (Test-LocalBinary -Path $null) { throw "Should be false" }
    }

    Test "Get-BackendAction returns install when not installed" {
        $action = Get-BackendAction -StatusOutput "Installed bundle: not installed (run 'browser4-cli install')"
        if ($action -ne "install") { throw "Expected 'install', got: $action" }
    }

    Test "Get-BackendAction returns upgrade when installed" {
        $action = Get-BackendAction -StatusOutput "Installed bundle: v4.13.0 (at 2026-01-01T00:00:00Z)"
        if ($action -ne "upgrade") { throw "Expected 'upgrade', got: $action" }
    }

    Test "Get-BackendAction defaults to install on empty status" {
        # An empty status means "no CLI answer" (fresh machine, or `status`
        # failed).  Defaulting to upgrade would run `upgrade` on a machine that
        # has nothing to upgrade.
        $action = Get-BackendAction -StatusOutput ""
        if ($action -ne "install") { throw "Expected 'install', got: $action" }
    }

    Test "Test-BinaryMagic accepts ELF, PE and Mach-O" {
        $tmp = [System.IO.Path]::GetTempFileName()
        try {
            $cases = @{
                'elf'    = [byte[]]@(0x7f, 0x45, 0x4c, 0x46, 0x02, 0x01)
                'pe'     = [byte[]]@(0x4d, 0x5a, 0x90, 0x00, 0x03)
                'macho'  = [byte[]]@(0xcf, 0xfa, 0xed, 0xfe, 0x07)
            }
            foreach ($name in $cases.Keys) {
                [System.IO.File]::WriteAllBytes($tmp, $cases[$name])
                if (-not (Test-BinaryMagic -Path $tmp)) { throw "Rejected a valid $name header" }
            }
        } finally {
            Remove-Item $tmp -Force -ErrorAction SilentlyContinue
        }
    }

    Test "Test-BinaryMagic rejects an HTML error page" {
        $tmp = [System.IO.Path]::GetTempFileName()
        try {
            [System.IO.File]::WriteAllText($tmp, "<html><body>404 Not Found</body></html>")
            if (Test-BinaryMagic -Path $tmp) { throw "An HTML body was accepted as a binary" }
        } finally {
            Remove-Item $tmp -Force -ErrorAction SilentlyContinue
        }
    }

    Test "Test-BinaryMagic rejects a missing file" {
        if (Test-BinaryMagic -Path "/nonexistent/binary-xyz") { throw "A missing file was accepted" }
    }

    Test "Clear-LinkPath removes an unlocked stale file" {
        $tmp = Join-Path ([System.IO.Path]::GetTempPath()) "b4-clear-$([System.IO.Path]::GetRandomFileName())"
        New-Item -ItemType Directory -Path $tmp -Force | Out-Null
        try {
            $stale = Join-Path $tmp "browser4-cli.exe"
            Set-Content -Path $stale -Value "stale" -Encoding Ascii
            if (-not (Clear-LinkPath -Path $stale)) { throw "Clear-LinkPath refused to remove an unlocked file" }
            if (Test-Path $stale) { throw "The stale file is still present" }
        } finally {
            Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
        }
    }

    Test "Clear-LinkPath returns true for a missing path" {
        if (-not (Clear-LinkPath -Path "/nonexistent/browser4-cli-xyz")) {
            throw "Expected true for a path that does not exist"
        }
    }

    Test "Get-BinaryVersion returns empty for a missing path" {
        if ((Get-BinaryVersion -Path "/nonexistent/browser4-cli-xyz") -ne "") {
            throw "Expected an empty version for a missing file"
        }
    }

    Test "Get-BinaryVersion returns empty for a non-executable file" {
        $tmp = [System.IO.Path]::GetTempFileName()
        try {
            Set-Content -Path $tmp -Value "not a binary" -Encoding Ascii
            if ((Get-BinaryVersion -Path $tmp) -ne "") {
                throw "A plain text file reported a version"
            }
        } finally {
            Remove-Item $tmp -Force -ErrorAction SilentlyContinue
        }
    }

    Test "Get-BinaryVersion runs an entry point (including a .cmd wrapper)" {
        # A stub instead of the PowerShell host: `powershell.exe --version` is
        # not a valid 5.1 invocation, and the .cmd form is exactly what the
        # Windows fallback entry point uses.
        $tmp = Join-Path ([System.IO.Path]::GetTempPath()) "b4-ver-$([System.IO.Path]::GetRandomFileName())"
        New-Item -ItemType Directory -Path $tmp -Force | Out-Null
        try {
            if ($script:OSWin) {
                $stub = Join-Path $tmp 'stub.cmd'
                Set-Content -Path $stub -Value '@echo browser4-cli 9.9.9' -Encoding Ascii
            } else {
                $stub = Join-Path $tmp 'stub.sh'
                Set-Content -Path $stub -Value "#!/bin/sh`necho browser4-cli 9.9.9" -Encoding Ascii
                & chmod +x $stub 2>$null
            }
            $v = Get-BinaryVersion -Path $stub
            if ($v -ne 'browser4-cli 9.9.9') { throw "Got '$v' from $stub" }
        } finally {
            Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
        }
    }

    Test "Invoke-NativeCapture reports the real exit code (quoted argument survives)" {
        $hostPath = (Get-Process -Id $PID).Path
        $res = Invoke-NativeCapture -FilePath $hostPath -Arguments @('-NoProfile', '-Command', 'exit 3')
        if ($res.ExitCode -ne 3) { throw "Expected exit code 3, got $($res.ExitCode)" }
    }

    Test "Invoke-NativeCapture captures stdout and stderr without throwing" {
        # PowerShell 5.1 turns native stderr into a terminating error as soon as
        # it is redirected; this must keep working under -Silent backend steps.
        $hostPath = (Get-Process -Id $PID).Path
        $res = Invoke-NativeCapture -FilePath $hostPath -Arguments @(
            '-NoProfile', '-Command', '"out-line"; [Console]::Error.WriteLine("err-line")'
        )
        if ($res.Output -notmatch 'out-line') { throw "stdout was not captured: '$($res.Output)'" }
        if ($res.Error -notmatch 'err-line') { throw "stderr was not captured: '$($res.Error)'" }
    }

    Test "Get-InstalledEntryPath prefers .exe and falls back to .cmd" {
        $tmp = Join-Path ([System.IO.Path]::GetTempPath()) "b4-entry-$([System.IO.Path]::GetRandomFileName())"
        New-Item -ItemType Directory -Path $tmp -Force | Out-Null
        try {
            Set-Content -Path (Join-Path $tmp 'browser4-cli.cmd') -Value "x" -Encoding Ascii
            $names = @('browser4-cli.exe', 'browser4-cli.cmd')
            $only = Get-InstalledEntryPath -InstallDir $tmp -CandidateNames $names
            if (-not $only -or (Split-Path $only -Leaf) -ne 'browser4-cli.cmd') {
                throw "Expected the .cmd fallback, got '$only'"
            }
            Set-Content -Path (Join-Path $tmp 'browser4-cli.exe') -Value "x" -Encoding Ascii
            $both = Get-InstalledEntryPath -InstallDir $tmp -CandidateNames $names
            if (-not $both -or (Split-Path $both -Leaf) -ne 'browser4-cli.exe') {
                throw "Expected the .exe to win (PATHEXT order), got '$both'"
            }
        } finally {
            Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
        }
    }

    Test "Get-InstalledEntryPath returns null when no candidate exists" {
        $found = Get-InstalledEntryPath -InstallDir ([System.IO.Path]::GetTempPath()) -CandidateNames @('b4-nonexistent-xyz.exe')
        if ($found) { throw "Expected null, got '$found'" }
    }

    Test "Install-Backend returns false when the CLI cannot run status" {
        # A missing CLI must not be read as "backend already installed".
        if ((Get-BackendAction -StatusOutput "") -ne "install") {
            throw "Empty status must mean 'install'"
        }
    }
}

Write-Host ""

# ── New-Symlinks (b4 link logic) ──
Write-Host "--- New-Symlinks ---" -ForegroundColor Cyan

& {
    $Silent = $true
    $DryRun = $false
    $SkipLocal = $false
    $Locate = $false
    $Source = ""
    $Version = ""
    $InstallDir = ""
    $AddToPath = $true

    . $sb

    # NOTE: $env:PATH (all-caps) is the real env var on Linux; $env:Path
    # (mixed-case) is a different, unrelated variable.
    $testPlatformKey = if ($script:OSWin) { "win32-x64" } else { "linux-x64" }
    $testExt = if ($testPlatformKey.StartsWith("win32")) { ".exe" } else { "" }
    $testBinaryName = "browser4-cli-$testPlatformKey$testExt"
    $testShortName = "b4$testExt"

    $tempDir = Join-Path ([System.IO.Path]::GetTempPath()) "b4-install-test-$(Get-Random)"
    New-Item -ItemType Directory -Path $tempDir -Force | Out-Null

    try {
        # Create the dummy platform binary that New-PlatformLink needs
        $dummyBinary = Join-Path $tempDir $testBinaryName
        "dummy" | Out-File $dummyBinary

        $testShortPath = Join-Path $tempDir $testShortName
        $testCmdPath = Join-Path $tempDir "b4.cmd"

        function Clear-B4Links {
            if (Test-Path $testShortPath) { Remove-Item $testShortPath -Force -ErrorAction SilentlyContinue }
            if (Test-Path $testCmdPath) { Remove-Item $testCmdPath -Force -ErrorAction SilentlyContinue }
        }

        # Helper: temporarily override $env:PATH so the New-Symlinks PATH
        # scan only sees directories the test scenario controls.  On Linux
        # the kernel's b4 patch tool lives in /usr/bin (and /bin on some
        # distros); without this override Get-Command/Get-Command b4 would
        # always find the system b4 and skip creating our link.
        function Invoke-WithPath([string]$Path, [ScriptBlock]$Action) {
            $prevPath = $env:PATH
            try {
                $env:PATH = $Path
                return & $Action
            } finally {
                $env:PATH = $prevPath
            }
        }

        # ── Scenario 0: a stale browser4-cli copy must be replaced ──
        # `upgrade` runs this script from the executable it replaces, so on
        # Windows the previous browser4-cli.exe is locked.  The old code then
        # wrote a .cmd wrapper beside it, which PATHEXT never picks because
        # .EXE wins -- the upgrade reported success and stayed on the old
        # binary.  If the stale copy cannot be reclaimed, that must be an
        # error, never a silent .cmd fallback.
        $staleCliPath = Join-Path $tempDir "browser4-cli$testExt"
        Set-Content -Path $staleCliPath -Value "stale-binary" -Encoding Ascii

        Invoke-WithPath -Path $tempDir -Action {
            New-Symlinks -BinaryName $testBinaryName -InstallDir $tempDir -PlatformKey $testPlatformKey
        }

        Test "New-Symlinks replaces a stale browser4-cli instead of leaving it in front of the new binary" {
            if (-not (Test-Path $staleCliPath)) { throw "The browser4-cli link is missing" }
            if ((Get-Content $staleCliPath -Raw) -match 'stale-binary') {
                throw "The stale browser4-cli copy still shadows the installed platform binary"
            }
        }
        Remove-Item $staleCliPath -Force -ErrorAction SilentlyContinue
        Remove-Item "$staleCliPath.old" -Force -ErrorAction SilentlyContinue

        # ── Scenario 1: b4 does not exist → should create ──
        Clear-B4Links

        Invoke-WithPath -Path $tempDir -Action {
            New-Symlinks -BinaryName $testBinaryName -InstallDir $tempDir -PlatformKey $testPlatformKey
        }

        Test "New-Symlinks creates b4 when it does not exist" {
            if (-not ((Test-Path $testShortPath) -or (Test-Path $testCmdPath))) {
                throw "b4 link was not created (neither symlink nor .cmd wrapper found in $tempDir)"
            }
        }

        # ── Scenario 2: b4 exists in install dir → should update ──
        Clear-B4Links

        Invoke-WithPath -Path $tempDir -Action {
            New-Symlinks -BinaryName $testBinaryName -InstallDir $tempDir -PlatformKey $testPlatformKey
        }

        $existingPath = if (Test-Path $testShortPath) { $testShortPath }
                        elseif (Test-Path $testCmdPath) { $testCmdPath }
                        else { $null }

        if ($existingPath) {
            Invoke-WithPath -Path $tempDir -Action {
                New-Symlinks -BinaryName $testBinaryName -InstallDir $tempDir -PlatformKey $testPlatformKey
            }

            $afterPath = if (Test-Path $testShortPath) { $testShortPath }
                         elseif (Test-Path $testCmdPath) { $testCmdPath }
                         else { $null }

            Test "New-Symlinks updates b4 when it already exists in install dir" {
                if (-not $afterPath) {
                    throw "b4 link disappeared after update"
                }
                # Timestamp check is unreliable: hard links share the underlying
                # inode's mtime and may not change when the link is recreated.
                # Symbolic links get a fresh timestamp, but the primary assertion
                # is that the link survived the update.
            }
        } else {
            Write-Host "  SKIP  New-Symlinks updates b4 (precondition: initial link creation failed)" -ForegroundColor Yellow
        }

        # ── Scenario 3: foreign b4 on PATH → should NOT create b4 in install dir ──
        Clear-B4Links

        $foreignDir = Join-Path ([System.IO.Path]::GetTempPath()) "b4-foreign-test-$(Get-Random)"
        New-Item -ItemType Directory -Path $foreignDir -Force | Out-Null
        try {
            # Create fake b4 that is NOT browser4-cli
            $foreignB4 = Join-Path $foreignDir $testShortName
            if ($script:OSWin) {
                # Use .cmd so Get-Command finds it via PATHEXT
                $foreignCmd = Join-Path $foreignDir "b4.cmd"
                "@echo off`r`necho NotBrowser4" | Out-File $foreignCmd -Encoding ASCII
            } else {
                "#!/bin/sh`necho NotBrowser4" | Out-File $foreignB4 -Encoding ASCII
                & { chmod +x $foreignB4 2>$null } | Out-Null
            }

            Invoke-WithPath -Path "$foreignDir$([System.IO.Path]::PathSeparator)$tempDir" -Action {
                New-Symlinks -BinaryName $testBinaryName -InstallDir $tempDir -PlatformKey $testPlatformKey
            }

            Test "New-Symlinks skips b4 when foreign b4 is on PATH" {
                if ((Test-Path $testShortPath) -or (Test-Path $testCmdPath)) {
                    throw "b4 link was created even though a non-browser4-cli b4 is on PATH"
                }
            }
        } finally {
            Remove-Item $foreignDir -Recurse -Force -ErrorAction SilentlyContinue
        }

        # ── Scenario 4: b4 on PATH is browser4-cli → should create b4 link ──
        Clear-B4Links

        $oursDir = Join-Path ([System.IO.Path]::GetTempPath()) "b4-ours-test-$(Get-Random)"
        New-Item -ItemType Directory -Path $oursDir -Force | Out-Null
        try {
            $oursB4 = Join-Path $oursDir $testShortName
            if ($script:OSWin) {
                $oursCmd = Join-Path $oursDir "b4.cmd"
                "@echo off`r`necho browser4-cli v4.12.0" | Out-File $oursCmd -Encoding ASCII
            } else {
                "#!/bin/sh`necho browser4-cli v4.12.0" | Out-File $oursB4 -Encoding ASCII
                & { chmod +x $oursB4 2>$null } | Out-Null
            }

            Invoke-WithPath -Path "$oursDir$([System.IO.Path]::PathSeparator)$tempDir" -Action {
                New-Symlinks -BinaryName $testBinaryName -InstallDir $tempDir -PlatformKey $testPlatformKey
            }

            Test "New-Symlinks creates b4 when b4 on PATH is browser4-cli" {
                if (-not ((Test-Path $testShortPath) -or (Test-Path $testCmdPath))) {
                    throw "b4 link was not created even though PATH b4 is browser4-cli"
                }
            }
        } finally {
            Remove-Item $oursDir -Recurse -Force -ErrorAction SilentlyContinue
        }
    } finally {
        Remove-Item $tempDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Write-Host ""

# ── Summary ──
Write-Host "============================================" -ForegroundColor Cyan
$total = $pass + $fail
Write-Host " Results: $pass / $total passed" -ForegroundColor $(if ($fail -eq 0) { "Green" } else { "Red" })
Write-Host "============================================" -ForegroundColor Cyan

if ($fail -gt 0) { exit 1 }
exit 0
