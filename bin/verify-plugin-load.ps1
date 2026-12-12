#requires -Version 7
<#
.SYNOPSIS
    Start the Browser4 runtime bundle and verify that a plugin is actually loaded.

.DESCRIPTION
    "Installed" and "loaded" are different things: a JAR can sit in plugins/ and
    still be skipped by the load policy, or its auto-configuration can fail to
    register. This script boots a runtime bundle on an isolated port (and, by
    default, an isolated data root) and verifies the runtime state over HTTP:

      1. GET /api/plugins        -> <PluginName> is listed with loaded=true
      2. GET /mcp/ready          -> the plugin's tool domains are wired
      3. GET /mcp/tools          -> the plugin's MCP tool names are advertised
      4. POST /mcp/call-tool     -> one tool answers without isError (optional)

    Exit codes: 0 = all checks passed, 1 = a check failed, 2 = setup/startup failed.

.PARAMETER PluginName
    Plugin manifest name to look for. Default: browser4-memory.

.PARAMETER Domains
    Tool domains the plugin must contribute (checked against /mcp/ready).
    Default: memory.

.PARAMETER Tools
    MCP tool names the plugin must advertise (checked against /mcp/tools).
    Default: memory_search, memory_read, memory_note, memory_forget.

.PARAMETER ProbeTool
    Tool invoked through POST /mcp/call-tool as an end-to-end probe. Empty or
    -SkipProbe disables the probe. Default: memory_search.

.PARAMETER ProbeArgumentsJson
    JSON object passed as the probe tool's arguments.

.PARAMETER Port
    Port for the verification backend. Default: 18183 (keeps off the dev server
    on 18182). The script refuses to run when the port is already in use.

.PARAMETER SkipBuild
    Reuse the newest runtime bundle under browser4-apps/browser4-bundle/target.
    Without it, the bundle is rebuilt from this checkout (Maven install + jlink).

.PARAMETER SkipProbe
    Skip the POST /mcp/call-tool probe.

.PARAMETER TimeoutSeconds
    Startup wait budget. Default: 300.

.PARAMETER KeepRunning
    Leave the verification backend running after the checks (prints its port/PID).

.EXAMPLE
    pwsh bin/verify-plugin-load.ps1

.EXAMPLE
    pwsh bin/verify-plugin-load.ps1 -SkipBuild -Port 18184

.EXAMPLE
    pwsh bin/verify-plugin-load.ps1 -PluginName browser4-seo -Domains seo -Tools seo_audit -ProbeTool seo_audit
#>
[CmdletBinding()]
param(
    [string]$PluginName = 'browser4-memory',

    [string[]]$Domains = @('memory'),

    [string[]]$Tools = @('memory_search', 'memory_read', 'memory_note', 'memory_forget'),

    [string]$ProbeTool = 'memory_search',

    [string]$ProbeArgumentsJson = '{"query":"plugin-load-probe","limit":1}',

    [int]$Port = 18183,

    [switch]$SkipBuild,

    [switch]$SkipProbe,

    [int]$TimeoutSeconds = 300,

    [switch]$KeepRunning
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

. (Join-Path $PSScriptRoot 'common/Util.ps1')
Set-Utf8ConsoleEncoding

$RepoRoot = Split-Path -Parent $PSScriptRoot
$BaseUrl = "http://127.0.0.1:$Port"
$PassCount = 0
$FailCount = 0
$StartedProcess = $null
$BackendLog = $null
$BackendErrorLog = $null
$DataRoot = $null

function Pass([string]$Message) {
    Write-Host "[PASS] $Message" -ForegroundColor Green
    $script:PassCount++
}

function Fail([string]$Message) {
    Write-Host "[FAIL] $Message" -ForegroundColor Red
    $script:FailCount++
}

function Info([string]$Message) {
    Write-Host "[INFO] $Message" -ForegroundColor DarkGray
}

function Stop-Backend {
    if ($null -ne $script:StartedProcess -and -not $script:StartedProcess.HasExited) {
        Stop-Process -Id $script:StartedProcess.Id -Force -ErrorAction SilentlyContinue
        try { Wait-Process -Id $script:StartedProcess.Id -Timeout 15 -ErrorAction SilentlyContinue } catch { }
    }
}

function Exit-Setup([string]$Message) {
    Write-Host "[FAIL] $Message" -ForegroundColor Red
    Write-Host "Verification aborted before the runtime checks ran." -ForegroundColor Yellow
    Stop-Backend
    exit 2
}

try {
    Write-Host '=== Browser4 plugin load verification ===' -ForegroundColor Cyan
    Info "Repo root : $RepoRoot"
    Info "Plugin    : $PluginName"
    Info "Port      : $Port"

    # ------------------------------------------------------------------
    # 1. Build the runtime bundle (first-party plugins are installed to the
    #    local repo by the bundle script, then copied into plugins/).
    # ------------------------------------------------------------------
    if (-not $SkipBuild) {
        $bundleScript = Join-Path $RepoRoot 'browser4-apps/browser4-bundle/build-runtime-bundle.ps1'
        if (-not (Test-Path $bundleScript)) {
            Exit-Setup "Runtime bundle build script not found: $bundleScript"
        }
        Info "Building the runtime bundle (mvn install + jlink); this is the slow path..."
        $global:LASTEXITCODE = 0
        try {
            & $bundleScript -SkipCli -SkipArchive
            $buildExitCode = if (Test-Path Variable:LASTEXITCODE) { $LASTEXITCODE } else { 0 }
            if ($buildExitCode -ne 0) {
                Exit-Setup "build-runtime-bundle.ps1 exited with $buildExitCode"
            }
        } catch {
            Exit-Setup "Runtime bundle build failed: $($_.Exception.Message)"
        }
    }

    # ------------------------------------------------------------------
    # 2. Resolve the bundle and prove the plugin JAR is where the server
    #    will look for it (plugins/ is resolved against the process CWD).
    # ------------------------------------------------------------------
    $workRoot = Join-Path $RepoRoot 'browser4-apps/browser4-bundle/target/runtime-bundle/_work'
    $bundleJson = Get-ChildItem -Path $workRoot -Recurse -Depth 3 -Filter 'runtime-bundle.json' -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime -Descending |
        Select-Object -First 1
    if (-not $bundleJson) {
        Exit-Setup "No runtime bundle found under $workRoot. Run without -SkipBuild, or build it with bin/build.ps1."
    }
    $BundleRoot = $bundleJson.Directory.FullName
    Info "Bundle    : $BundleRoot"

    $PluginsDir = Join-Path $BundleRoot 'plugins'
    $PluginJars = @(Get-ChildItem -Path $PluginsDir -Filter "$PluginName-*.jar" -ErrorAction SilentlyContinue)
    if ($PluginJars.Count -eq 0) {
        Exit-Setup @"
$PluginName is missing from $PluginsDir.
Build and install the plugin, then rebuild the bundle:
    mvn install -pl browser4-plugins/$PluginName -DskipTests
    (or re-run this script without -SkipBuild)
"@
    }
    Pass "plugin JAR in plugins/: $($PluginJars[0].Name)"

    # ------------------------------------------------------------------
    # 3. Start an isolated backend (own port, own data root, own log).
    # ------------------------------------------------------------------
    $portInUse = $false
    try {
        $probe = [System.Net.Sockets.TcpClient]::new()
        $probe.Connect('127.0.0.1', $Port)
        $probe.Close()
        $portInUse = $true
    } catch { }
    if ($portInUse) {
        Exit-Setup "Port $Port is already in use. Pass -Port <free port>, or stop the process holding it."
    }

    $javaExe = Join-Path $BundleRoot (Join-Path 'runtime/bin' $(if ($IsWindows) { 'java.exe' } else { 'java' }))
    if (-not (Test-Path $javaExe)) {
        Exit-Setup "Bundled Java runtime not found: $javaExe"
    }
    $tempRoot = [System.IO.Path]::GetTempPath()
    $libWildcard = (Join-Path $BundleRoot 'lib') + [System.IO.Path]::DirectorySeparatorChar + '*'
    $dataRoot = Join-Path $tempRoot ("browser4-plugin-verify-" + [Guid]::NewGuid().ToString('N'))
    $script:DataRoot = $dataRoot
    New-Item -ItemType Directory -Force -Path $dataRoot | Out-Null

    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
    $BackendLog = Join-Path $tempRoot "browser4-plugin-verify-$stamp.out.log"
    $BackendErrorLog = Join-Path $tempRoot "browser4-plugin-verify-$stamp.err.log"
    Info "Logs      : $BackendLog"

    $argLine = "-Dbrowser4.data.root=`"$dataRoot`" " +
        "-cp `"$libWildcard`" " +
        "ai.platon.pulsar.apps.Browser4BundleApplicationKt " +
        "--server.port=$Port"
    Info "Starting backend..."
    $StartedProcess = Start-Process -FilePath $javaExe `
        -ArgumentList $argLine `
        -WorkingDirectory $BundleRoot `
        -RedirectStandardOutput $BackendLog `
        -RedirectStandardError $BackendErrorLog `
        -PassThru

    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    $up = $false
    while ((Get-Date) -lt $deadline) {
        if ($StartedProcess.HasExited) {
            Exit-Setup "Backend exited during startup (exit code $($StartedProcess.ExitCode)). See $BackendLog"
        }
        try {
            $health = Invoke-RestMethod -Uri "$BaseUrl/actuator/health" -TimeoutSec 3
            if ($health.status -eq 'UP') {
                $up = $true
                break
            }
        } catch { }
        Start-Sleep -Milliseconds 800
    }
    if (-not $up) {
        Exit-Setup "Backend did not become healthy within $TimeoutSeconds s. See $BackendLog"
    }
    Pass "backend healthy on $BaseUrl"

    # ------------------------------------------------------------------
    # 4. Checks over the public HTTP surface.
    # ------------------------------------------------------------------
    $plugins = Invoke-RestMethod -Uri "$BaseUrl/api/plugins" -TimeoutSec 15
    $pluginInfo = $plugins | Where-Object {
        ($null -ne $_.manifest -and $_.manifest.name -eq $PluginName) -or
        ($_.fileName -like "$PluginName-*.jar")
    } | Select-Object -First 1
    if ($null -eq $pluginInfo) {
        Fail "plugin '$PluginName' is not listed by /api/plugins"
    } elseif (-not $pluginInfo.loaded) {
        Fail "plugin '$PluginName' is installed but NOT loaded (enabled=$($pluginInfo.enabled))"
    } else {
        $version = if ($null -ne $pluginInfo.manifest) { $pluginInfo.manifest.version } else { 'unknown' }
        Pass "plugin '$PluginName' loaded (version $version)"
    }

    $ready = Invoke-RestMethod -Uri "$BaseUrl/mcp/ready" -TimeoutSec 20
    $advertisedDomains = @($ready.domains)
    foreach ($domain in $Domains) {
        if ($advertisedDomains -contains $domain) {
            Pass "tool domain '$domain' is wired"
        } else {
            Fail "tool domain '$domain' is missing (advertised: $($advertisedDomains -join ', '))"
        }
    }

    $advertisedTools = @((Invoke-RestMethod -Uri "$BaseUrl/mcp/tools" -TimeoutSec 30).tools)
    foreach ($tool in $Tools) {
        if ($advertisedTools -contains $tool) {
            Pass "tool '$tool' is advertised"
        } else {
            Fail "tool '$tool' is missing from /mcp/tools"
        }
    }

    if (-not $SkipProbe -and $ProbeTool) {
        $probeArgs = '{}' | ConvertFrom-Json
        if ($ProbeArgumentsJson) {
            $probeArgs = $ProbeArgumentsJson | ConvertFrom-Json
        }
        $body = @{ tool = $ProbeTool; arguments = $probeArgs } | ConvertTo-Json -Depth 8
        try {
            $response = Invoke-RestMethod -Method Post -Uri "$BaseUrl/mcp/call-tool" `
                -ContentType 'application/json' -Body $body -TimeoutSec 60
            if ($response.isError) {
                Fail "probe '$ProbeTool' returned isError (errorCode=$($response.errorCode))"
            } else {
                Pass "probe '$ProbeTool' answered successfully"
            }
        } catch {
            Fail "probe '$ProbeTool' failed: $($_.Exception.Message)"
        }
    }

    # ------------------------------------------------------------------
    # 5. Verdict.
    # ------------------------------------------------------------------
    Write-Host ''
    if ($FailCount -eq 0) {
        Write-Host "RESULT: PASS ($PassCount checks)" -ForegroundColor Green
    } else {
        Write-Host "RESULT: FAIL ($FailCount failed, $PassCount passed)" -ForegroundColor Red
        if ($BackendLog) { Write-Host "Backend log: $BackendLog" -ForegroundColor Yellow }
    }
} finally {
    if ($KeepRunning -and $null -ne $StartedProcess -and -not $StartedProcess.HasExited) {
        Write-Host "Backend kept running on $BaseUrl (PID $($StartedProcess.Id))." -ForegroundColor Yellow
    } else {
        Stop-Backend
        if ($DataRoot) {
            Remove-Item -LiteralPath $DataRoot -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}

exit $(if ($FailCount -eq 0) { 0 } else { 1 })