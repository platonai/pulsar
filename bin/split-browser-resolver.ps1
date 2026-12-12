#!/usr/bin/env pwsh
<#
.SYNOPSIS
    把一个内置 BrowserBinaryResolver 拆成独立 jar 模块（半自动）。

.DESCRIPTION
    对应 Browser4 的「每个浏览器一个 jar」架构：resolver 实现通过 ServiceLoader 被
    BrowserBinaryResolverRegistry 发现，因此新增浏览器不需要改核心模块、不需要重新编译。

    脚本自动完成机械步骤：
      1. 新建 browser4-plugins/<ArtifactId> 模块骨架
      2. 生成 pom.xml（parent 为 browser4-pdk，宿主依赖降为 provided，
         自动检测源码是否需要 jackson-databind）
      3. 移动 resolver 源码（package 保持不变，调用方无需改 import）
      4. 写 META-INF/services 注册文件
      5. 写 META-INF/browser4-plugin.json 插件描述
      6. 从 BrowserBinaryResolverRegistry.builtInResolvers 删除该条目
      7. 在 browser4-plugins/pom.xml 注册 <module>
      8. 把新模块加入 browser4-bundle / browser4-standalone 的依赖，保持产品默认仍支持该浏览器
      9. 迁移指定的测试类（复制原文件 import 头 + 括号配平的类块）
     10. 扫描残留引用，打印必须人工处理的清单

    脚本不替你决定的事（只在第 10 步报告）：
      - 跨浏览器测试（如 NonChromiumBrowserSmokeTest 同时引用三款浏览器）搬到哪个模块
      - Registry 的 <id>Resolver 便捷属性是否还需要保留

.PARAMETER Id
    resolver 的 id，同时也是 channel 名，例如 ego-lite / lightpanda / moli。

.PARAMETER ArtifactId
    新模块的 Maven artifactId，例如 browser4-browser-egolite。

.PARAMETER ClassName
    要拆出的 resolver 类名，例如 EgoLiteBinaryResolver。

.PARAMETER TestClass
    要一起迁移的测试类名（可多个），例如 EgoLiteBinaryResolverTest。
    测试类所在的文件会自动定位。

.PARAMETER RepoRoot
    仓库根目录，默认是脚本所在目录的上一级。

.PARAMETER SkipBundle
    不修改 browser4-bundle 的依赖列表（拆出的浏览器将默认不进入运行时 bundle）。

.PARAMETER DryRun
    只打印将要执行的操作，不写任何文件。

.EXAMPLE
    # 先看会改什么
    pwsh ./bin/split-browser-resolver.ps1 -Id ego-lite -ArtifactId browser4-browser-egolite `
        -ClassName EgoLiteBinaryResolver -TestClass EgoLiteBinaryResolverTest -DryRun

.EXAMPLE
    # 真正执行
    pwsh ./bin/split-browser-resolver.ps1 -Id ego-lite -ArtifactId browser4-browser-egolite `
        -ClassName EgoLiteBinaryResolver -TestClass EgoLiteBinaryResolverTest
#>
param(
    [Parameter(Mandatory = $true)][string]$Id,
    [Parameter(Mandatory = $true)][string]$ArtifactId,
    [Parameter(Mandatory = $true)][string]$ClassName,
    [string[]]$TestClass = @(),
    [string]$RepoRoot = (Split-Path $PSScriptRoot -Parent),
    [switch]$SkipBundle,
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'

# ---------------------------------------------------------------------------
# 常量与路径
# ---------------------------------------------------------------------------
$Package = 'ai.platon.pulsar.protocol.browser.resolver'
$PackagePath = 'ai/platon/pulsar/protocol/browser/resolver'
$ServiceFile = "META-INF/services/$Package.BrowserBinaryResolver"

$CoreDir = Join-Path $RepoRoot 'browser4-core'
$ProtocolDir = Join-Path $CoreDir 'browser4-protocol'
$PluginsDir = Join-Path $RepoRoot 'browser4-plugins'
$ModuleDir = Join-Path $PluginsDir $ArtifactId
$PluginsPom = Join-Path $PluginsDir 'pom.xml'
$BundlePom = Join-Path $RepoRoot 'browser4-apps/browser4-bundle/pom.xml'
$RegistryFile = Join-Path $ProtocolDir "src/main/kotlin/$PackagePath/BrowserBinaryResolverRegistry.kt"
$SourceFile = Join-Path $ProtocolDir "src/main/kotlin/$PackagePath/$ClassName.kt"

$changed = [System.Collections.Generic.List[string]]::new()
$todo = [System.Collections.Generic.List[string]]::new()

function Write-Step([string]$Message) { Write-Host "==> $Message" -ForegroundColor Cyan }
function Write-Done([string]$Message) { Write-Host "  ok  $Message" -ForegroundColor Green }
function Write-Skip([string]$Message) { Write-Host "  --  $Message" -ForegroundColor DarkGray }
function Write-Warn2([string]$Message) { Write-Host "  !!  $Message" -ForegroundColor Yellow }

function Invoke-Write([string]$Path, [string]$Content, [string]$What) {
    if ($DryRun) {
        Write-Skip "would write $What -> $Path"
    } else {
        New-Item -ItemType Directory -Force -Path (Split-Path $Path -Parent) | Out-Null
        Set-Content -Path $Path -Value $Content -NoNewline -Encoding utf8
        Write-Done "wrote $What"
    }
    $changed.Add("write: $Path")
}

# ---------------------------------------------------------------------------
# 预检：源文件存在、目标模块不存在、Registry 仍有该条目
# ---------------------------------------------------------------------------
Write-Step "预检"

if (-not (Test-Path $SourceFile)) {
    if ($DryRun) { Write-Warn2 "找不到 resolver 源码 $SourceFile（DryRun 继续，可能已拆过）" }
    else { throw "找不到 resolver 源码：$SourceFile" }
}
if (Test-Path $ModuleDir) {
    if ($DryRun) { Write-Warn2 "目标模块已存在（DryRun 继续）" }
    else { throw "目标模块已存在：$ModuleDir（如需重来请先删除该目录）" }
}

$registryText = if (Test-Path $RegistryFile) { Get-Content $RegistryFile -Raw } else { '' }
$registryEntryPattern = '(?m)^\s*' + [regex]::Escape($ClassName) + '\(\),?\s*$'
if ($registryText -notmatch $registryEntryPattern) {
    if ($DryRun) { Write-Warn2 "Registry.builtInResolvers 里找不到 $ClassName 条目（DryRun 继续，可能已拆过）" }
    else { throw "在 $RegistryFile 的 builtInResolvers 里找不到 $ClassName 条目，无法安全删除" }
}

# 版本号沿用根 pom，与其它子模块保持一致
$rootPomText = Get-Content (Join-Path $RepoRoot 'pom.xml') -Raw
if ($rootPomText -notmatch '(?s)<artifactId>browser4</artifactId>\s*<version>([^<]+)</version>') {
    throw "无法从根 pom.xml 读取项目版本号"
}
$Version = $Matches[1]

# 显示名：ego-lite -> Ego Lite
$Title = (Get-Culture).TextInfo.ToTitleCase(($Id -replace '-', ' '))

# jackson 只在源码确实用到时才加依赖（DryRun 时默认 false，继续）
if (Test-Path $SourceFile) {
    $needsJackson = (Get-Content $SourceFile -Raw) -match 'com\.fasterxml\.jackson'
} else {
    $needsJackson = $false
}

Write-Done "源码 $ClassName.kt，版本 $Version，jackson=$needsJackson"

# ---------------------------------------------------------------------------
# 1. 骨架目录
# ---------------------------------------------------------------------------
Write-Step "创建模块骨架 $ArtifactId"
$dirs = @(
    (Join-Path $ModuleDir "src/main/kotlin/$PackagePath"),
    (Join-Path $ModuleDir "src/main/resources/META-INF/services"),
    (Join-Path $ModuleDir "src/test/kotlin/$PackagePath")
)
foreach ($dir in $dirs) {
    if ($DryRun) {
        Write-Skip "would create $dir"
    } else {
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
    }
}
$changed.Add("dir: $ModuleDir")

# ---------------------------------------------------------------------------
# 2. pom.xml
# ---------------------------------------------------------------------------
Write-Step "生成 pom.xml"

$jacksonBlock = if ($needsJackson) {
    @'
        <!-- postLaunchHook 写 Profile Preferences（JSON）需要；宿主已提供，插件不打包 -->
        <dependency>
            <groupId>com.fasterxml.jackson.core</groupId>
            <artifactId>jackson-databind</artifactId>
            <scope>provided</scope>
        </dependency>

'@
} else { '' }

$pom = @"
<?xml version="1.0" encoding="UTF-8"?>
<!-- Licensed to the Apache Software Foundation (ASF) under one or more contributor
	license agreements. See the NOTICE file distributed with this work for additional
	information regarding copyright ownership. The ASF licenses this file to
	you under the Apache License, Version 2.0 (the "License"); you may not use
	this file except in compliance with the License. You may obtain a copy of
	the License at http://www.apache.org/licenses/LICENSE-2.0 Unless required
	by applicable law or agreed to in writing, software distributed under the
	License is distributed on an "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS
	OF ANY KIND, either express or implied. See the License for the specific
	language governing permissions and limitations under the License. -->
<project xmlns="http://maven.apache.org/POM/4.0.0" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
         xsi:schemaLocation="http://maven.apache.org/POM/4.0.0 http://maven.apache.org/xsd/maven-4.0.0.xsd">
    <modelVersion>4.0.0</modelVersion>

    <parent>
        <groupId>ai.platon.pulsar</groupId>
        <artifactId>browser4-pdk</artifactId>
        <version>$Version</version>
        <relativePath>../../browser4-pdk/pom.xml</relativePath>
    </parent>

    <artifactId>$ArtifactId</artifactId>

    <name>Browser4 Browser $Title</name>
    <description>
        $ClassName — a ServiceLoader-registered BrowserBinaryResolver. Adding this jar to
        the classpath enables the "$Id" channel without touching the core registry.
    </description>

    <dependencies>
        <dependency>
            <groupId>ai.platon.pulsar</groupId>
            <artifactId>browser4-protocol</artifactId>
            <scope>provided</scope>
        </dependency>

$jacksonBlock        <!-- Test dependencies: JUnit 5 -->
        <dependency>
            <groupId>org.junit.jupiter</groupId>
            <artifactId>junit-jupiter-api</artifactId>
            <scope>test</scope>
        </dependency>
        <dependency>
            <groupId>org.junit.jupiter</groupId>
            <artifactId>junit-jupiter-engine</artifactId>
            <scope>test</scope>
        </dependency>
        <dependency>
            <groupId>org.junit.jupiter</groupId>
            <artifactId>junit-jupiter-params</artifactId>
            <scope>test</scope>
        </dependency>
    </dependencies>
</project>
"@
Invoke-Write (Join-Path $ModuleDir 'pom.xml') $pom 'pom.xml'

# ---------------------------------------------------------------------------
# 3. 移动源码
# ---------------------------------------------------------------------------
Write-Step "移动 $ClassName.kt"
$targetSource = Join-Path $ModuleDir "src/main/kotlin/$PackagePath/$ClassName.kt"
if ($DryRun) {
    Write-Skip "would move $SourceFile -> $targetSource"
} else {
    Copy-Item $SourceFile $targetSource
    Remove-Item $SourceFile
    Write-Done "moved $ClassName.kt"
}
$changed.Add("move: $SourceFile -> $targetSource")

# ---------------------------------------------------------------------------
# 4. ServiceLoader 注册文件
# ---------------------------------------------------------------------------
Write-Step "写 META-INF/services 注册文件"
Invoke-Write (Join-Path $ModuleDir "src/main/resources/$ServiceFile") "$Package.$ClassName`n" 'service registration'

# ---------------------------------------------------------------------------
# 4b. 插件描述文件（browser4-plugins 下的模块都需要）
# ---------------------------------------------------------------------------
Write-Step "写 META-INF/browser4-plugin.json"
$manifest = @"
{
  "name": "$ArtifactId",
  "version": "1.0.0",
  "sdkVersion": "`${parent.version}",
  "description": "$ClassName - a ServiceLoader-registered BrowserBinaryResolver; enables the $Id channel.",
  "dependsOn": ["browser4-protocol"]
}
"@
Invoke-Write (Join-Path $ModuleDir 'src/main/resources/META-INF/browser4-plugin.json') $manifest 'plugin manifest'

# ---------------------------------------------------------------------------
# 5. 从 Registry 的 builtInResolvers 删除
# ---------------------------------------------------------------------------
Write-Step "更新 BrowserBinaryResolverRegistry.builtInResolvers"
$newRegistry = ($registryText -split "`r?`n" | Where-Object { $_ -notmatch $registryEntryPattern }) -join "`r`n"
if ($DryRun) {
    Write-Skip "would remove line matching '$ClassName(),'"
} else {
    Set-Content -Path $RegistryFile -Value $newRegistry -NoNewline -Encoding utf8
    Write-Done "removed $ClassName from builtInResolvers"
}
$changed.Add("edit: $RegistryFile")

# ---------------------------------------------------------------------------
# 6. 在 browser4-plugins/pom.xml 注册 module
# ---------------------------------------------------------------------------
Write-Step "在 browser4-plugins/pom.xml 注册 module"
$pluginsPomText = Get-Content $PluginsPom -Raw
$moduleLine = "        <module>$ArtifactId</module>"
if ($pluginsPomText -match [regex]::Escape("<module>$ArtifactId</module>")) {
    Write-Skip "module 已注册"
} else {
    $anchor = '        <module>browser4-browser-obscura</module>'
    if ($pluginsPomText.Contains($anchor)) {
        $pluginsPomText = $pluginsPomText.Replace($anchor, $anchor + "`r`n" + $moduleLine)
    } else {
        throw "找不到可插入 <module> 的锚点，请手工在 browser4-plugins/pom.xml 添加"
    }
    if ($DryRun) {
        Write-Skip "would add <module>$ArtifactId</module>"
    } else {
        Set-Content -Path $PluginsPom -Value $pluginsPomText -NoNewline -Encoding utf8
        Write-Done "registered module $ArtifactId"
    }
    $changed.Add("edit: $PluginsPom")
}

# ---------------------------------------------------------------------------
# 7. 加入 runtime bundle 依赖
# ---------------------------------------------------------------------------
Write-Step "同步 browser4-bundle 依赖"
if ($SkipBundle) {
    Write-Skip "已指定 -SkipBundle，跳过"
    $todo.Add("bundle：拆出的 $ArtifactId 不会进入运行时 bundle；如需要请手工加入 browser4-bundle/pom.xml")
} elseif (-not (Test-Path $BundlePom)) {
    Write-Warn2 "找不到 $BundlePom，跳过"
    $todo.Add("找不到 browser4-bundle/pom.xml，请确认新模块是否需要进入产品包")
} else {
    $bundleText = Get-Content $BundlePom -Raw
    if ($bundleText -match [regex]::Escape("<artifactId>$ArtifactId</artifactId>")) {
        Write-Skip "bundle 已包含 $ArtifactId"
    } else {
        $depPattern = '(?s)<dependency>\s*<groupId>[^<]*</groupId>\s*<artifactId>browser4-protocol</artifactId>.*?</dependency>'
        $match = [regex]::Match($bundleText, $depPattern)
        if (-not $match.Success) {
            Write-Warn2 "bundle 里找不到 browser4-protocol 依赖块"
            $todo.Add("bundle：手工把 $ArtifactId 加入 browser4-bundle/pom.xml 依赖")
        } else {
            $newDep = @"
        <!-- $ClassName (ServiceLoader-discovered browser resolver) -->
        <dependency>
            <groupId>ai.platon.pulsar</groupId>
            <artifactId>$ArtifactId</artifactId>
        </dependency>
"@
            $bundleText = $bundleText.Insert($match.Index + $match.Length, "`r`n" + $newDep)
            if ($DryRun) {
                Write-Skip "would add $ArtifactId to browser4-bundle dependencies"
            } else {
                Set-Content -Path $BundlePom -Value $bundleText -NoNewline -Encoding utf8
                Write-Done "added $ArtifactId to bundle"
            }
            $changed.Add("edit: $BundlePom")
        }
    }
}

# ---------------------------------------------------------------------------
# 7b. 加入 browser4-standalone 依赖（如果存在）
# ---------------------------------------------------------------------------
$StandalonePom = Join-Path $RepoRoot 'browser4-apps/browser4-standalone/pom.xml'
Write-Step "同步 browser4-standalone 依赖"
if ($SkipBundle) {
    Write-Skip "-SkipBundle 指定，跳过 standalone"
} elseif (-not (Test-Path $StandalonePom)) {
    Write-Skip "standalone pom 不存在，跳过"
} else {
    $staText = Get-Content $StandalonePom -Raw
    if ($staText -match [regex]::Escape("<artifactId>$ArtifactId</artifactId>")) {
        Write-Skip "standalone 已包含 $ArtifactId"
    } else {
        # standalone 里 browser4-protocol 也有（和 bundle 同锚点）
        $depPattern = '(?s)<dependency>\s*<groupId>[^<]*</groupId>\s*<artifactId>browser4-protocol</artifactId>.*?</dependency>'
        $match = [regex]::Match($staText, $depPattern)
        if (-not $match.Success) {
            Write-Warn2 "standalone 里找不到 browser4-protocol 依赖块"
            $todo.Add("standalone：手工把 $ArtifactId 加入 browser4-standalone/pom.xml 依赖")
        } else {
            $newDep = @"

        <!-- $ClassName (ServiceLoader-discovered browser resolver) -->
        <dependency>
            <groupId>ai.platon.pulsar</groupId>
            <artifactId>$ArtifactId</artifactId>
        </dependency>
"@
            $staText = $staText.Insert($match.Index + $match.Length, $newDep)
            if ($DryRun) {
                Write-Skip "would add $ArtifactId to browser4-standalone dependencies"
            } else {
                Set-Content -Path $StandalonePom -Value $staText -NoNewline -Encoding utf8
                Write-Done "added $ArtifactId to standalone"
            }
            $changed.Add("edit: $StandalonePom")
        }
    }
}

# ---------------------------------------------------------------------------
# 7c. 加入根 pom.xml dependencyManagement（让 reactor 隐式继承版本）
# ---------------------------------------------------------------------------
$RootPom = Join-Path $RepoRoot 'pom.xml'
Write-Step "同步根 pom dependencyManagement 版本声明"
if (-not (Test-Path $RootPom)) {
    Write-Warn2 "找不到根 pom.xml，跳过"
} else {
    $rootText = Get-Content $RootPom -Raw
    if ($rootText -match [regex]::Escape("<artifactId>$ArtifactId</artifactId>")) {
        Write-Skip "根 pom dependencyManagement 已包含 $ArtifactId"
    } else {
        # 锚点：browser4-browser artifactId 条目之后（第一个 browser4-* 运行时模块）
        $depMgmtPattern = '(?s)<dependency>\s*<groupId>ai\.platon\.pulsar</groupId>\s*<artifactId>browser4-browser</artifactId>\s*<version>\$\{project\.version\}</version>\s*</dependency>'
        $match = [regex]::Match($rootText, $depMgmtPattern)
        if (-not $match.Success) {
            Write-Warn2 "根 pom 里找不到 browser4-browser 依赖块"
            $todo.Add("根 pom dependencyManagement：手工加 $ArtifactId 的版本声明")
        } else {
            $newDep = @"

            <!-- $ClassName (ServiceLoader-discovered browser resolver) -->
            <dependency>
                <groupId>ai.platon.pulsar</groupId>
                <artifactId>$ArtifactId</artifactId>
                <version>`${project.version}</version>
            </dependency>
"@
            $rootText = $rootText.Insert($match.Index + $match.Length, $newDep)
            if ($DryRun) {
                Write-Skip "would add $ArtifactId to root pom dependencyManagement"
            } else {
                Set-Content -Path $RootPom -Value $rootText -NoNewline -Encoding utf8
                Write-Done "added $ArtifactId to root pom dependencyManagement"
            }
            $changed.Add("edit: $RootPom")
        }
    }
}

# ---------------------------------------------------------------------------
# 8. 迁移测试类
# ---------------------------------------------------------------------------
function Get-ClassBlock([string]$Text, [string]$ClassName) {
    $match = [regex]::Match($Text, "(?m)^class\s+$([regex]::Escape($ClassName))\b")
    if (-not $match.Success) { return $null }

    $start = $match.Index
    $brace = $Text.IndexOf('{', $start)
    if ($brace -lt 0) { return $null }

    $depth = 0
    for ($i = $brace; $i -lt $Text.Length; $i++) {
        $ch = $Text[$i]
        if ($ch -eq '{') { $depth++ }
        elseif ($ch -eq '}') {
            $depth--
            if ($depth -eq 0) {
                return [pscustomobject]@{
                    Start = $start
                    Length = $i - $start + 1
                    Body = $Text.Substring($start, $i - $start + 1)
                }
            }
        }
    }
    return $null
}

foreach ($testName in $TestClass) {
    Write-Step "迁移测试类 $testName"

    $hit = Get-ChildItem -Path (Join-Path $ProtocolDir 'src/test/kotlin') -Recurse -Filter *.kt |
        Select-String -Pattern "(?m)^class\s+$([regex]::Escape($testName))\b" -List

    if (-not $hit) {
        Write-Warn2 "在 browser4-protocol 测试里找不到 $testName"
        $todo.Add("测试：手工迁移 $testName")
        continue
    }

    $testFile = $hit.Path
    $testText = Get-Content $testFile -Raw
    $block = Get-ClassBlock $testText $testName
    if (-not $block) {
        Write-Warn2 "$testName 的类块无法括号配平，请手工迁移"
        $todo.Add("测试：手工迁移 $testName（括号配平失败，文件 $testFile）")
        continue
    }

    # 新文件 = package + 原文件全部 import + 类块
    $imports = ([regex]::Matches($testText, '(?m)^import\s+[^\r\n]+') |
        ForEach-Object { $_.Value }) -join "`n"
    $newTest = "package $Package`n`n$imports`n`n$($block.Body)`n"

    $targetTest = Join-Path $ModuleDir "src/test/kotlin/$PackagePath/$testName.kt"
    Invoke-Write $targetTest $newTest "$testName.kt"

    # 原文件删掉该类块
    $remain = $testText.Remove($block.Start, $block.Length)
    $remain = $remain -replace "(\r?\n){3,}", "`r`n`r`n"
    if ($DryRun) {
        Write-Skip "would remove $testName from $([System.IO.Path]::GetFileName($testFile))"
    } else {
        Set-Content -Path $testFile -Value $remain -NoNewline -Encoding utf8
        Write-Done "removed $testName from original test file"
    }
    $changed.Add("edit: $testFile")

    $todo.Add("测试：核对 $targetTest 的 import 是否有多余项，并确认原文件剩余测试仍然编译")
}

# ---------------------------------------------------------------------------
# 9. 扫描残留引用
# ---------------------------------------------------------------------------
Write-Step "扫描残留引用"

# Registry 里的便捷属性名：ego-lite -> egoLiteResolver
$accessor = ($Id -replace '-([a-z])', { $_.Groups[1].Value.ToUpper() }) + 'Resolver'

$scanRoots = @(
    (Join-Path $CoreDir 'browser4-protocol/src'),
    (Join-Path $RepoRoot 'browser4-rest/src'),
    (Join-Path $RepoRoot 'browser4-agentic/src'),
    (Join-Path $RepoRoot 'browser4-agent-tools/src'),
    (Join-Path $RepoRoot 'browser4-boot/src'),
    (Join-Path $RepoRoot 'browser4-tests')
) | Where-Object { Test-Path $_ }

$references = @()
foreach ($root in $scanRoots) {
    $references += Get-ChildItem -Path $root -Recurse -Filter *.kt -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -notlike "*$ModuleDir*" -and $_.FullName -notlike '*\target\*' } |
        ForEach-Object {
            $file = $_
            Select-String -Path $file.FullName -Pattern "\b$([regex]::Escape($ClassName))\b","\b$accessor\b" -ErrorAction SilentlyContinue |
                ForEach-Object { "$($_.Path):$($_.LineNumber)  $($_.Line.Trim())" }
        }
}
$references = $references | Sort-Object -Unique

if ($references.Count -eq 0) {
    Write-Done "没有残留引用"
} else {
    Write-Host "  仍有 $($references.Count) 处引用 $ClassName：" -ForegroundColor Yellow
    $references | ForEach-Object { Write-Host "    $_" -ForegroundColor Yellow }
    $todo.Add("引用：上述文件仍需手工处理（跨模块测试搬到哪个模块、或改为按 channel 选择）")
}

# Registry 的便捷属性在生产代码里已无引用时提示清理
$todo.Add("清理：检查 BrowserBinaryResolverRegistry.$accessor 便捷属性是否还需要（拆分后它依赖模块在 classpath）")
$todo.Add("展示：SystemStatusController.browsers() 已默认把非内置 resolver 标为 'service-loader'，无需修改")

# ---------------------------------------------------------------------------
# 汇总
# ---------------------------------------------------------------------------
Write-Host ''
Write-Host '==== 汇总 ====' -ForegroundColor Cyan
Write-Host "改动 $(if ($DryRun) { '（DryRun，未落盘）' } else { '' })："
$changed | ForEach-Object { Write-Host "  - $_" }

Write-Host ''
Write-Host '待人工处理：' -ForegroundColor Yellow
$todo | Sort-Object -Unique | ForEach-Object { Write-Host "  [ ] $_" }

Write-Host ''
Write-Host '验证命令：' -ForegroundColor Cyan
Write-Host "  .\mvnw.cmd -pl browser4-plugins/$ArtifactId -am test"
Write-Host "  .\mvnw.cmd -pl browser4-core/browser4-protocol test"
Write-Host "  cd browser4-apps/browser4-standalone; ..\..\mvnw.cmd -DskipTests package"
