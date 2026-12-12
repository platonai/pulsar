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
    Create and push a release tag for the current version. Dry-run by default.

.DESCRIPTION
    Reads the version from the VERSION file, runs prerelease consistency checks
    (delegating to version.mjs), shows the changes since the previous release,
    and creates + pushes a vX.Y.Z tag that triggers the release workflow.

    main is the single release source and every release syncs it: the tag must
    be created from the latest origin/main commit. When HEAD is ahead of
    origin/main (the normal case when releasing from an X.Y.x maintenance
    branch), the script fast-forwards main to HEAD and pushes it before
    creating the tag. When origin/main has commits that are not in HEAD the
    release is aborted — merge origin/main into the branch first. release.yml
    hard-fails any tag that is not the latest main (or the tip of the matching
    release branch), so the workflow never rewrites main to match a tag.

    By default the script runs in DRY RUN mode: it performs all read-only
    checks, previews the tag and release notes, and exits without changing
    anything. Pass -Apply to actually create and push the tag.

    Release notes: by default the script does NOT call an AI agent. Notes are
    built from the commit list into categorized sections (Features, Fixes,
    Performance, ...; chore/ci/style/revert/build and version-bump commits are
    skipped). Pass -Agent auto to opt in: the AI agent generates ONLY the
    "What's New" highlights section on top of those sections (backend
    auto-resolved via coworker/scripts/workers/agent.ps1: dsh (preferred),
    claude, codex, kimi, or gh copilot), or -Agent <name> to pin a specific
    backend (dsh, claude, kimi, codex, copilot). The combined notes are used as
    the annotated tag message (unless -message is given) and shown as a preview.

    Non-interactive hosts (CI/automation): set BROWSER4_RELEASE_YES=1 to
    auto-confirm every prompt and to auto-skip the release-message prompt
    (Read-Host throws in NonInteractive PowerShell). The pre-rename name
    BROWSER4_RELEASE_ASSUME_YES is still honoured as a legacy alias;
    BROWSER4_RELEASE_YES wins when both are set.

.PARAMETER remote
    The git remote to push the tag to (default: "origin").

.PARAMETER message
    Explicit release message for the annotated tag. Takes precedence over
    AI-generated release notes.

.PARAMETER Apply
    Actually create and push the tag. Without this flag the script runs in
    dry-run mode (default).

.PARAMETER DryRun
    Explicit dry-run mode. This is the default; the flag exists for clarity and
    for callers (e.g. monitor-release.ps1) that forward a verbatim flag.

.PARAMETER Agent
    Generate AI release notes using an agent backend. Values: auto (resolve the
    backend via coworker/scripts/workers/agent.ps1: dsh (preferred), opencode,
    claude, kimi, codex, or gh copilot), or a specific backend name (dsh,
    opencode, claude, kimi, codex, copilot). Without this flag the script uses
    the raw commit list and
    never invokes an AI agent. A pinned backend overrides $env:BROWSER4_AGENT
    and the config.psd1 backend order for this invocation.

.PARAMETER SyncMain
    Deprecated no-op kept for compatibility. Fast-forwarding main to HEAD is
    unconditional on every release now, so passing the flag changes nothing;
    the script only notes that it is no longer needed.

.PARAMETER Force
    Allow overwriting an existing tag. Overwriting is destructive — deleting
    and re-pushing a tag can re-trigger the release workflow, and the workflow
    fails if a GitHub release for that tag already exists. -Force is required
    even under BROWSER4_RELEASE_YES: automation must opt in deliberately
    instead of auto-confirming the overwrite.

.EXAMPLE
    .\bin\release\trigger-release.ps1                       # dry run (preview only)
    .\bin\release\trigger-release.ps1 -Apply                    # syncs main, then creates + pushes the tag
    .\bin\release\trigger-release.ps1 -Apply -message "Hotfix for login crash"
    .\bin\release\trigger-release.ps1 -Apply -Force         # overwrite an existing tag
    .\bin\release\trigger-release.ps1 -Agent auto           # dry run, AI notes (auto backend)
    .\bin\release\trigger-release.ps1 -Agent dsh            # dry run, AI notes via dsh
#>

param(
    [string]$remote = "origin",
    [string]$message = "",
    [switch]$Apply,
    [switch]$DryRun,
    # Accepted for compatibility only — every release syncs main now.
    [switch]$SyncMain,
    [switch]$Force,
    [ValidateSet('auto', 'dsh', 'opencode', 'claude', 'kimi', 'codex', 'copilot')]
    [string]$Agent = ""
)

$ErrorActionPreference = "Stop"

# Dry run is the default. -Apply opts into real execution; -DryRun is an
# explicit (redundant) confirmation of the default.
$isDryRun = $DryRun -or -not $Apply

# AI release notes are opt-in via -Agent. Any non-empty value (auto or a
# pinned backend name) enables them; ValidateSet guards the allowed values.
$useAgent = [bool]$Agent

# -Agent auto leaves the backend to the normal resolution chain
# (config.psd1 order); a pinned name overrides it via $env:BROWSER4_AGENT,
# the canonical override honored first by config.ps1's Get-AgentBackend.
if ($Agent -and $Agent -ne 'auto') {
    $env:BROWSER4_AGENT = $Agent
}

# -SyncMain used to be the opt-in for fast-forwarding main before tagging.
# The sync is unconditional now (releases must never be cut from a commit
# main cannot reach), so the flag is only tolerated, never required.
if ($SyncMain) {
    Write-Host "Note: -SyncMain is a no-op now — every release fast-forwards main to HEAD automatically." -ForegroundColor DarkGray
}

$repoRoot = (git rev-parse --show-toplevel 2>$null)
Set-Location $repoRoot

# ── Non-interactive confirmation ────────────────────────────────────
# Every prompt routes through Confirm-Step. When the non-interactive flag
# is set (CI / automation / non-TTY shells), all prompts auto-confirm
# (or auto-skip for the optional release message) instead of calling
# Read-Host, which fails in NonInteractive mode.
#
# Two names are honoured. BROWSER4_RELEASE_YES is the canonical switch;
# BROWSER4_RELEASE_ASSUME_YES is the name the first implementation shipped
# (2b5b3581da) and the name bin/release/README.md kept documenting after the
# rename (c214e2d4a8). Automation written against those docs would otherwise
# fall through to Read-Host and die in a NonInteractive host, so the alias
# keeps working, with a migration hint. The canonical name wins when both
# are set.
function Get-NonInteractiveFlag {
    if ($env:BROWSER4_RELEASE_YES) { return 'BROWSER4_RELEASE_YES' }
    if ($env:BROWSER4_RELEASE_ASSUME_YES) { return 'BROWSER4_RELEASE_ASSUME_YES' }
    return ''
}

if (-not $env:BROWSER4_RELEASE_YES -and $env:BROWSER4_RELEASE_ASSUME_YES) {
    Write-Warning "BROWSER4_RELEASE_ASSUME_YES is a legacy alias - prefer BROWSER4_RELEASE_YES (see bin/release/README.md)."
}

function Confirm-Step {
    param([string]$Prompt, [string]$Default = '')
    if (Get-NonInteractiveFlag) {
        # A caller that passes -Default (the release-message prompt passes '')
        # wants exactly that value on a non-interactive host - auto-skip.
        # Testing the *presence* of the parameter instead of its truthiness is
        # what makes an empty default mean "skip" instead of falling through
        # to 'y' and annotating the tag with a literal "y".
        if ($PSBoundParameters.ContainsKey('Default')) { return $Default }
        return 'y'
    }
    return Read-Host $Prompt
}

function Test-ReleaseWingetManifest {
    <#
    .SYNOPSIS
        Validate the winget manifest that release.yml stamps for this version.

    .DESCRIPTION
        release.yml's "Stamp winget installer hash" step hard-fails when
        cli/browser4-launcher/installer/winget/Browser4/<version>/ is missing or
        its PackageVersion/InstallerUrl do not match the tag.  That failure only
        surfaces ~30 minutes into the run, after the tag is pushed and
        browser4-cli is already on npm (v4.17.1-v4.17.4 all shipped that way),
        so the same check has to run before the tag exists.

        Prerelease versions (-rc.N / -alpha.N / -beta.N) skip the installer job
        entirely, so they need no manifest.

    .OUTPUTS
        PSCustomObject with Required, Ok and Issues. Required is $false for
        prereleases; Ok is $false when the manifest is missing or stale.
    #>
    param(
        [Parameter(Mandatory = $true)][string]$RepoRoot,
        [Parameter(Mandatory = $true)][string]$Version
    )

    $result = [pscustomobject]@{
        Required = $true
        Ok       = $true
        Issues   = [System.Collections.Generic.List[string]]::new()
    }

    if ($Version -match '-') {
        $result.Required = $false
        return $result
    }

    $relDir = "cli/browser4-launcher/installer/winget/Browser4/$Version"
    $dir = Join-Path $RepoRoot $relDir

    # The three required manifest files plus the optional zh-CN locale — the
    # workflow zips and stamps the whole directory, so a half-copied one would
    # publish a broken winget submission.
    $files = @(
        'Browser4.yaml',
        'Browser4.installer.yaml',
        'Browser4.locale.en-US.yaml',
        'Browser4.locale.zh-CN.yaml'
    )

    $missing = @($files | Where-Object { -not (Test-Path -LiteralPath (Join-Path $dir $_)) })
    if ($missing.Count -gt 0) {
        $result.Ok = $false
        $result.Issues.Add(
            "No winget manifest for $Version ($relDir): missing $($missing -join ', '). " +
            "Run 'pwsh bin/release/new-winget-manifest.ps1 -Version $Version' (the version bump normally does this) " +
            "or copy the previous version's directory there and update PackageVersion in all four files " +
            "plus InstallerUrl in Browser4.installer.yaml."
        )
        return $result
    }

    $escaped = [regex]::Escape($Version)
    foreach ($file in $files) {
        $path = Join-Path $dir $file
        $text = Get-Content -LiteralPath $path -Raw
        if ($text -notmatch "(?m)^PackageVersion:\s*$escaped\s*$") {
            $result.Ok = $false
            $result.Issues.Add("$relDir/${file}: PackageVersion is not $Version.")
        }
    }

    $installerText = Get-Content -LiteralPath (Join-Path $dir 'Browser4.installer.yaml') -Raw
    $expectedUrl = "https://github.com/platonai/Browser4/releases/download/v$Version/Browser4-Setup-$Version-x64.exe"
    if ($installerText -notmatch "(?m)^\s*InstallerUrl:\s*$([regex]::Escape($expectedUrl))\s*$") {
        $result.Ok = $false
        $result.Issues.Add(
            "$relDir/Browser4.installer.yaml: InstallerUrl must be $expectedUrl."
        )
    }

    return $result
}

# Import common utility script
. (Join-Path $repoRoot "bin" "common" "Util.ps1")

Fix-Encoding-UTF8

Write-Host "Working in: $repoRoot"

if ($isDryRun) {
    Write-Host ""
    Write-Host "═══════════════════════════════════════════════════════════" -ForegroundColor Yellow
    Write-Host "  DRY RUN MODE — nothing will be created or pushed." -ForegroundColor Yellow
    Write-Host "  Re-run with -Apply to actually create and push the tag." -ForegroundColor Yellow
    Write-Host "═══════════════════════════════════════════════════════════" -ForegroundColor Yellow
}

# Check if we're in a git repo
if (!(Test-Path ".git")) {
    Write-Error "Not a git repository"
    exit 1
}

# Check current branch
$branch = git rev-parse --abbrev-ref HEAD

Write-Host "Current branch: $branch"

# Check for uncommitted changes
$status = git status --porcelain
if ($status) {
    Write-Warning "Uncommitted changes detected"
    if (-not $isDryRun) {
        $continue = Confirm-Step "Continue anyway? (y/n)"
        if ($continue -ne 'y') {
            Write-Host "Cancelled"
            exit 0
        }
    }
}

# ═══════════════════════════════════════════════════════════════════
# Main-branch guard: every release syncs main. main is the single release
# source — release.yml verifies the tag points at the latest origin/main
# (or the tip of the matching X.Y.x release branch) and aborts the workflow
# otherwise. Fail fast here instead of pushing a tag that CI will reject.
#
# HEAD ahead of main (the normal case when releasing from X.Y.x) is
# fast-forwarded automatically: `git push <remote> HEAD:main` updates the
# remote branch without a branch switch, and git itself rejects a
# non-fast-forward push. main ahead of HEAD aborts the release — main has
# work this branch does not, so it has to be merged in first.
# ═══════════════════════════════════════════════════════════════════

Write-Host ""
Write-Host "Verifying HEAD is the latest $remote/main ..."
git fetch $remote main 2>$null
$fetchExit = $LASTEXITCODE
if ($null -eq $fetchExit) { $fetchExit = -1 }

$headSha = git rev-parse HEAD
$mainSha = git rev-parse "$remote/main" 2>$null
$mainResolved = ($null -ne $mainSha -and $mainSha)

if (-not $mainResolved -or $fetchExit -ne 0) {
    # The main-branch guard is the core release invariant — release.yml
    # hard-fails any tag that is not on the latest origin/main. It must never
    # be skipped silently: an Apply run aborts here (the pushed tag would be
    # rejected by CI anyway); a dry run warns and continues the preview
    # because nothing is pushed in preview mode.
    $why = if (-not $mainResolved) {
        "Could not resolve $remote/main (git fetch exit code $fetchExit)."
    } else {
        "git fetch $remote main failed (exit code $fetchExit) — $remote/main may be stale."
    }
    if ($isDryRun) {
        Write-Warning "$why Dry-run preview continues unverified — run -Apply only when $remote is reachable."
    } else {
        Write-Error "$why Aborting: a tag pushed without verification would be rejected by release.yml."
        exit 1
    }
} elseif ($headSha -ne $mainSha) {
    # Can HEAD fast-forward main? (origin/main must be an ancestor of HEAD)
    git merge-base --is-ancestor $mainSha $headSha 2>$null
    $ffOk = ($LASTEXITCODE -eq 0)
    $currentBranch = git rev-parse --abbrev-ref HEAD

    if (-not $ffOk) {
        # main has commits that never flowed through this branch. Syncing is
        # impossible without rewriting history and release.yml would reject
        # the tag, so abort with the concrete fix instead of asking a
        # question whose only safe answer is "no".
        $mainAhead = git rev-list --count "HEAD..$remote/main" 2>$null
        if (-not $mainAhead) { $mainAhead = '?' }
        Write-Warning "⚠  $remote/main is ahead of this branch by $mainAhead commit(s) — main has commits that never flowed through ${currentBranch}:"
        git log --oneline --no-merges "HEAD..$remote/main" 2>$null | Select-Object -First 10 | ForEach-Object { Write-Warning "      $_" }
        if ($isDryRun) {
            Write-Warning "A release from this branch would abort: main cannot be fast-forwarded to HEAD."
            Write-Warning "Merge $remote/main into $currentBranch, push it, then re-run the release."
        } else {
            Write-Error "Cannot sync main: $remote/main has $mainAhead commit(s) that are not in $currentBranch."
            Write-Error "Merge $remote/main into $currentBranch, push it, then re-run the release."
            exit 1
        }
    } elseif ($isDryRun) {
        Write-Host "HEAD is ahead of $remote/main — would fast-forward main to HEAD:" -ForegroundColor Cyan
        Write-Host "  git push $remote HEAD:main   (fast-forward only, no branch switch)" -ForegroundColor DarkGray
    } else {
        Write-Host "HEAD is ahead of $remote/main — fast-forwarding main to HEAD ..." -ForegroundColor Cyan

        # No branch switch: a release may run with a deliberately dirty tree
        # (the overwrite/force paths), and switching branches would carry or
        # reject those changes. git rejects a non-fast-forward push, so the
        # fast-forward guarantee is enforced by git, not by this script.
        git push $remote "HEAD:main"
        if ($LASTEXITCODE -ne 0) {
            Write-Error "Failed to fast-forward $remote/main to HEAD (git push exit code $LASTEXITCODE)."
            exit 1
        }

        # Refresh the tracking ref and mirror the update into the local main
        # branch when it is not checked out anywhere. The local ref is a
        # convenience; the remote is the source of truth.
        git fetch $remote main 2>$null
        git fetch $remote "main:refs/heads/main" 2>$null | Out-Null

        $mainSha = git rev-parse "$remote/main" 2>$null
        if ($headSha -ne $mainSha) {
            Write-Error "Main sync verification failed: $remote/main ($mainSha) is not HEAD ($headSha) after the push."
            exit 1
        }
        Write-Host "[OK] $remote/main fast-forwarded to HEAD ($mainSha)" -ForegroundColor Green
    }
} else {
    Write-Host "[OK] HEAD is the latest $remote/main ($mainSha)"
}

# Read and process version
$version = (Get-Content "VERSION").Trim()
Write-Host "Version from file: $version"

if ($version.EndsWith("-SNAPSHOT")) {
    $version = $version.Replace("-SNAPSHOT", "")
    Write-Host "Cleaned version: $version"
}

# Validate version format (support rc tags like x.y.z-rc.1)
if ($version -notmatch "^\d+\.\d+\.\d+(?:-rc\.\d+)?$") {
    Write-Error "Invalid version format: $version"
    exit 1
}

# ═══════════════════════════════════════════════════════════════════
# Prerelease checks: version consistency across all files (VERSION,
# pom.xml, Cargo.toml, package.json) and next-patch guard against
# the last GitHub release.  Delegates to version.mjs so there is a
# single source of truth for all version-comparison logic.
# ═══════════════════════════════════════════════════════════════════

Write-Host ""
Write-Host "Running prerelease checks (version.mjs prerelease-check)..."

$checkScript = Join-Path $repoRoot "bin" "version.mjs"
if (!(Test-Path $checkScript)) {
    Write-Error "version.mjs not found at: $checkScript"
    exit 1
}

# Capture stdout only — prerelease-check writes JSON to stdout and
# exits 0 (all OK) or 1 (issues found).
$checkOutput = node $checkScript prerelease-check 2>$null
$checkExitCode = $LASTEXITCODE

if ($null -eq $checkExitCode) {
    Write-Error "Failed to run node. Is Node.js installed and on PATH?"
    exit 1
}

if ($null -eq $checkOutput -or ($checkOutput -is [string] -and $checkOutput.Trim() -eq '')) {
    Write-Error "Prerelease check produced no output. Verify node is installed and version.mjs exists at: $checkScript"
    exit 1
}

# Parse JSON output from version.mjs
$parseOk = $true
try {
    if ($checkOutput -is [array]) {
        $checkJson = ($checkOutput -join "`n") | ConvertFrom-Json
    } else {
        $checkJson = $checkOutput | ConvertFrom-Json
    }
} catch {
    $parseOk = $false
    Write-Warning "Could not parse prerelease-check output."
    if ($checkOutput) {
        Write-Host "Raw output:"
        Write-Host $checkOutput
    }
    if (-not $isDryRun) {
        $confirm = Confirm-Step "Continue anyway? (y/n)"
        if ($confirm -ne 'y') {
            Write-Host "Cancelled"
            exit 0
        }
    }
    Write-Host "Proceeding despite parse failure..."
}

if ($parseOk) {
    if ($checkExitCode -eq 0) {
        # All checks passed
        Write-Host "[OK] All version files consistent (v$($checkJson.currentVersion))"
        if ($checkJson.lastRelease) {
            Write-Host "[OK] v$($checkJson.currentVersion) is the next patch after $($checkJson.lastRelease)"
        } else {
            Write-Host "[OK] First release — no previous release to compare against"
        }
    } else {
        # Issues found — display them clearly and ask for confirmation
        Write-Host ""
        Write-Warning "Prerelease checks found issues:"
        Write-Host ""

        if (-not $checkJson.consistent) {
            Write-Host "  Version inconsistency across files:"
            foreach ($issue in $checkJson.issues) {
                Write-Host "    - $issue"
            }
            Write-Host ""
            Write-Host "  Run 'node bin/version.mjs sync' to fix version mismatches."
            Write-Host ""
        }

        if (-not $checkJson.isNextPatch) {
            Write-Host "  Version is not the next patch after the last release:"
            Write-Host "    Last release:       $($checkJson.lastRelease)"
            Write-Host "    Current version:    v$($checkJson.currentVersion)"
            if ($checkJson.expectedNextPatch) {
                Write-Host "    Expected next patch: v$($checkJson.expectedNextPatch)"
            }
            Write-Host ""
            Write-Host "  Run 'node bin/version.mjs auto' to auto-bump to the next patch."
            Write-Host ""
        }

        if (-not $isDryRun) {
            $confirm = Confirm-Step "Continue anyway? (y/n)"
            if ($confirm -ne 'y') {
                Write-Host "Cancelled"
                exit 0
            }
        }
        Write-Host "Proceeding despite version issues..."
    }
}

# ═══════════════════════════════════════════════════════════════════
# Winget manifest gate — the Windows installer ships with every stable
# release, and release.yml's "Stamp winget installer hash" step throws when
# the manifest for this version is missing or stale.  That failure lands
# after the tag is pushed and browser4-cli is already on npm (v4.17.1,
# v4.17.2, v4.17.3 and v4.17.4 all needed a second run because of it), so it
# must be caught here — before anything is pushed.
#
# Dry-run : warn and continue (preview mode stays read-only and friendly).
# -Apply  : hard-fail — a manifest-less tag can only produce a failed release.
# ═══════════════════════════════════════════════════════════════════
$wingetCheck = Test-ReleaseWingetManifest -RepoRoot $repoRoot -Version $version
if ($wingetCheck.Required -and -not $wingetCheck.Ok) {
    Write-Host ""
    Write-Warning "Winget manifest check failed for v${version}:"
    foreach ($issue in $wingetCheck.Issues) {
        Write-Host "  - $issue" -ForegroundColor Yellow
    }
    Write-Host ""
    if ($isDryRun) {
        Write-Warning "Dry run continues; a real release (-Apply) would abort here — release.yml cannot stamp a missing winget manifest."
    } else {
        Write-Error "Refusing to tag v${version}: release.yml's 'Stamp winget installer hash' step would fail ~30 minutes in, after the tag and the npm publish. Run 'pwsh bin/release/new-winget-manifest.ps1 -Version $version' (the version bump normally does this), commit the result, and re-run."
        exit 1
    }
} elseif ($wingetCheck.Required) {
    Write-Host "[OK] Winget manifest present for v$version" -ForegroundColor Green
}

# ═══════════════════════════════════════════════════════════════════
# Skill-doc lint — release gate for M1-M8 methodology conformance.
# The linter lives at bin/skill-doc-lint.ps1 and checks every .md
# under skills/: frontmatter, title/H1 match, SKILL.md name/ directory,
# template section presence and order (per tier), line-count budgets,
# relative-link resolution, callout emoji, and warning-text uniqueness
# outside SKILL.md §5. Without this gate, non-conforming skill docs ship
# and only surface later in `cargo test skills` or CI lint.
#
# Dry-run : warn and continue (preview mode stays friendly).
# -Apply  : hard-fail — a non-conforming SKILL.md cannot ship.
# The linter also honors `-Strict`, which promotes M6 advisory-level
# over-target references into hard failures — a release gate must use it.
# ═══════════════════════════════════════════════════════════════════
$skillLintScript = Join-Path $repoRoot 'bin' 'skill-doc-lint.ps1'
$skillDir = Join-Path $repoRoot 'skills'
if ((Test-Path -LiteralPath $skillLintScript) -and (Test-Path -LiteralPath $skillDir)) {
    Write-Host ""
    Write-Host "Running skill-doc-lint (-Strict, M1-M8 conformance)..."
    $lintOutput = & $skillLintScript -Strict -Path $skillDir 2>&1
    $lintExit = $LASTEXITCODE

    $lintOutput | ForEach-Object { Write-Host "  $_" }

    if ($lintExit -ne 0) {
        $lintSummary = ($lintOutput | Where-Object { $_ -match '^checked\s+\d+\s+files' } | Select-Object -First 1)
        if ($isDryRun) {
            Write-Host ""
            Write-Warning "Skill-doc-lint found issues (exit $lintExit) — dry-run continues preview."
            Write-Warning "Fix before -Apply: pwsh bin/skill-doc-lint.ps1 -Strict -Path skills"
        } else {
            Write-Host ""
            Write-Error "Skill-doc-lint failed (exit $lintExit) — non-conforming skill docs cannot ship."
            Write-Error "Run pwsh bin/skill-doc-lint.ps1 -Strict -Path skills and fix every reported issue."
            exit 1
        }
    } else {
        Write-Host "[OK] Skill-doc-lint passed." -ForegroundColor Green
    }
} elseif (-not (Test-Path -LiteralPath $skillLintScript)) {
    Write-Host ""
    Write-Warning "skill-doc-lint.ps1 not found at $skillLintScript — skipping (unexpected in this repo)."
} else {
    Write-Host ""
    Write-Warning "skills/ directory not found at $skillDir — skipping skill-doc-lint."
}

$newTag = "v$version"

# Check if tag already exists
$existingTag = git tag -l $newTag
if ($existingTag) {
    if ($isDryRun) {
        Write-Warning "Tag '$newTag' already exists (would be overwritten with -Apply -Force)."
    } else {
        # Overwriting a tag is destructive — deleting + re-pushing can
        # re-trigger the release workflow or collide with an existing GitHub
        # release. It therefore requires an explicit -Force, which is NOT
        # auto-granted by BROWSER4_RELEASE_YES: automation must opt in.
        if (-not $Force) {
            Write-Error "Tag '$newTag' already exists. Pass -Force to overwrite it — without it the script refuses to touch an existing tag."
            exit 1
        }
        Write-Host "Tag '$newTag' already exists"

        # If the remote tag has already been consumed by a GitHub release,
        # overwriting it will re-trigger release.yml against an existing
        # release and the workflow fails. Best-effort check via gh.
        $remoteTag = git ls-remote --tags $remote "refs/tags/$newTag" 2>$null
        if ($remoteTag) {
            $releaseExists = $false
            try {
                gh release view $newTag 2>$null | Out-Null
                $releaseExists = ($LASTEXITCODE -eq 0)
            } catch {
                Write-Warning "Could not verify GitHub release status for '$newTag' (gh unavailable?) — overwriting may re-trigger the workflow."
            }
            if ($releaseExists) {
                Write-Warning "A GitHub release for '$newTag' already exists."
                $confirm = Confirm-Step "Overwrite anyway? The re-triggered workflow may fail. (y/n)"
                if ($confirm -ne 'y') {
                    Write-Host "Cancelled"
                    exit 0
                }
            } else {
                Write-Warning "Remote tag '$newTag' exists on $remote — deleting and re-pushing it may re-trigger the release workflow."
            }
        }

        $confirm = Confirm-Step "Do you want to overwrite it? (y/n)"
        if ($confirm -ne 'y') {
            Write-Host "Cancelled"
            exit 0
        }
        try {
            # Delete local tag
            git tag -d $newTag
            if ($LASTEXITCODE -ne 0) { throw "git tag -d failed (exit code $LASTEXITCODE)" }
            Write-Host "Deleted local tag: $newTag"

            # Delete remote tag if it exists
            if ($remoteTag) {
                git push $remote --delete $newTag
                if ($LASTEXITCODE -ne 0) { throw "git push --delete failed (exit code $LASTEXITCODE)" }
                Write-Host "Deleted remote tag: $newTag"
            }
        } catch {
            Write-Error "Failed to delete existing tag: $_"
            exit 1
        }
    }
}

function Get-TagSortKey {
    param(
        [string]$Tag
    )

    $clean = $Tag -replace '^v',''
    if ($clean -notmatch '^(?<base>\d+\.\d+\.\d+)(?:-rc\.(?<rc>\d+))?$') {
        return $null
    }

    $baseVersion = [version]$matches['base']
    $rcValue = if ($matches['rc']) { [int]$matches['rc'] } else { [int]::MaxValue }

    return [pscustomobject]@{
        Base = $baseVersion
        Rc = $rcValue
    }
}

# Get previous tag for release notes. The filter must accept the v-prefixed
# rc form (vX.Y.Z-rc.N): this script itself creates tags as "v$version", so an
# rc release was previously never picked as the previous tag — release notes
# spanned back to the last full release instead of the previous rc.
$tagCandidates = git tag --list | Where-Object { $_ -match '^v?\d+\.\d+\.\d+(-rc\.\d+)?$' }
$prevTag = $tagCandidates |
        ForEach-Object {
            $key = Get-TagSortKey $_
            if ($key) {
                [pscustomobject]@{ Tag = $_; Base = $key.Base; Rc = $key.Rc }
            }
        } |
        Sort-Object Base, Rc -Descending |
        Select-Object -First 1 |
        ForEach-Object { $_.Tag }

# Capture the raw change list (used for AI release notes and as the fallback)
$changesText = ''
if ($prevTag) {
    Write-Host "`nChanges since $prevTag :"
    $changes = git log --oneline --no-merges "$prevTag..HEAD"
    if ($changes) {
        $changesText = ($changes | Out-String).Trim()
        $changes | ForEach-Object { Write-Host "  - $_" }
    } else {
        Write-Host "  No changes"
    }
} else {
    Write-Host "`nRecent commits:"
    $recentCommits = git log --oneline --no-merges -5
    $changesText = ($recentCommits | Out-String).Trim()
    $recentCommits | ForEach-Object { Write-Host "  • $_" }
}

# ═══════════════════════════════════════════════════════════════════
# AI agent helpers — generate release notes via an available agent.
# Reuses coworker/scripts/workers/agent.ps1 (the canonical per-backend
# invocation) when present, so dsh/claude/kimi/codex/copilot all work
# with their correct CLI flags and Windows stdin handling.
# ═══════════════════════════════════════════════════════════════════

# Dot-source the agent helpers at SCRIPT scope. Dot-sourcing inside a
# function scopes the defined functions to that function only, so
# Invoke-Agent would not be visible to Invoke-ReleaseNotesAgent below
# (it failed with: "The term 'Invoke-Agent' is not recognized").
# Forward slashes on purpose: Join-Path does not translate backslashes on
# Linux/macOS, and a literal backslash path makes Test-Path -LiteralPath fail —
# which would silently disable the -Agent feature there (same cross-platform
# pitfall documented in monitor-release.ps1).
$script:AgentScriptPath = Join-Path $repoRoot 'coworker/scripts/workers/agent.ps1'
$script:AgentHelpersLoaded = $false
if (Test-Path -LiteralPath $script:AgentScriptPath) {
    try {
        . $script:AgentScriptPath
        if (Get-Command Invoke-Agent -ErrorAction SilentlyContinue) {
            $script:AgentHelpersLoaded = $true
        }
    } catch {
        $script:AgentHelpersLoaded = $false
    }
}

$script:ReleaseAgent = @{ Initialized = $false; Backend = ''; Executable = '' }

function Initialize-ReleaseAgent {
    if ($script:ReleaseAgent.Initialized) { return }
    $script:ReleaseAgent.Initialized = $true

    if (-not $script:AgentHelpersLoaded) { return }

    try {
        $command = Get-AgentCommand -RepoRoot $repoRoot -WorkingDirectory $repoRoot
        if ($command -and $command.Executable) {
            $script:ReleaseAgent.Backend = [string]$command.Backend
            $script:ReleaseAgent.Executable = [string]$command.Executable
        }
    } catch {
        # Agent resolution failed — leave the agent state empty (no agent).
    }
}

function Test-ReleaseAgentAvailable {
    Initialize-ReleaseAgent
    if (-not $script:ReleaseAgent.Executable) { return $false }
    return ($null -ne (Get-Command $script:ReleaseAgent.Executable -ErrorAction SilentlyContinue))
}

function Invoke-ReleaseNotesAgent {
    param(
        [string]$Changes,
        [string]$Version
    )

    if (-not (Test-ReleaseAgentAvailable)) { return $null }
    if ([string]::IsNullOrWhiteSpace($Changes)) { return $null }

    # Release scale stats for the prompt (match the shown commit list).
    $statsText = ''
    if ($prevTag) {
        $commitCount = (git rev-list --count --no-merges "$prevTag..HEAD" 2>$null) -as [int]
        $contributorCount = ((git shortlog -sn --no-merges "$prevTag..HEAD" 2>$null) | Where-Object { $_.Trim() } | Measure-Object).Count
        if ($commitCount -gt 0) { $statsText = "$commitCount commits from $contributorCount contributors" }
    }

    $prompt = @"
Write the "What's New" highlights section for a software release.

Repository: Browser4
Version: $Version
Release stats: $statsText

Analyze the commit list below and write a concise "What's New" section
summarizing this release for end users.

Style:
- English, concise, user-facing and scannable: an optional one-sentence
  lead followed by 3-5 bullet points.
- Lead with the biggest user-visible wins. Mention the release scale
  (commits/contributors) only if it reads naturally.
- Do not restate the version or release date (the release title already
  has them) and do not repeat the categorized change list — focus on
  value and impact instead.
- If any change affects install or upgrade steps, call it out explicitly.
- No commit hashes; no markdown headings; no code fences; no preamble
  such as "Here are the release notes".

Commit list (most recent first):
---
$Changes
---
"@

    try {
        $notes = Invoke-Agent -Prompt $prompt -RepoRoot $repoRoot -WorkingDirectory $repoRoot -CaptureOutput -TimeoutSeconds 300
        if ($notes -is [string] -and -not [string]::IsNullOrWhiteSpace($notes)) {
            # Strip any stray leading/trailing code fences the agent may emit.
            $cleaned = $notes -replace '^\s*```[a-zA-Z]*\s*', '' -replace '\s*```\s*$', ''
            $cleaned = $cleaned.Trim()
            if ($cleaned) { return $cleaned }
        }
    } catch {
        Write-Warning "Agent release-notes generation failed: $($_.Exception.Message)"
    }

    return $null
}

# ── Build commit-derived release note sections (deterministic) ─────────
# Classifies each commit by conventional-commit type into categorized
# markdown sections. Chore/ci/style/revert/build commits and version-bump
# noise are skipped; non-conventional subjects land in "Other".
function Get-ReleaseNoteSections {
    param(
        [string]$Changes
    )

    if ([string]::IsNullOrWhiteSpace($Changes)) { return '' }

    $sectionTitles = @{
        feat     = 'Features'
        fix      = 'Fixes'
        perf     = 'Performance'
        refactor = 'Refactor'
        docs     = 'Documentation'
        test     = 'Tests'
    }
    $skippedTypes = @('chore', 'ci', 'style', 'revert', 'build')
    $otherTitle = 'Other'

    $groups = @{}
    foreach ($line in ($Changes -split "`r?`n")) {
        $subject = $line -replace '^\s*[0-9a-f]{7,40}\s+', ''
        if ([string]::IsNullOrWhiteSpace($subject)) { continue }

        if ($subject -match '^(?<type>[a-zA-Z]+)(?:\([^)]*\))?:\s*(?<desc>.*)$') {
            $type = $matches['type'].ToLower()
            $desc = $matches['desc'].Trim()
            if ($type -in $skippedTypes -or -not $desc) { continue }
            $section = if ($sectionTitles.ContainsKey($type)) { $sectionTitles[$type] } else { $otherTitle }
        } else {
            $desc = $subject.Trim()
            if (-not $desc) { continue }
            # Skip version-bump noise (e.g. "Auto-bump version to X.Y.Z-SNAPSHOT").
            if ($desc -match '^(auto-?bump|bump version|prepare release|release prep)') { continue }
            $section = $otherTitle
        }

        if (-not $groups.ContainsKey($section)) {
            $groups[$section] = [System.Collections.Generic.List[string]]::new()
        }
        $groups[$section].Add($desc)
    }

    $order = @('Features', 'Fixes', 'Performance', 'Refactor', 'Documentation', 'Tests', 'Other')
    $sb = [System.Text.StringBuilder]::new()
    foreach ($section in $order) {
        if ($groups.ContainsKey($section) -and $groups[$section].Count -gt 0) {
            [void]$sb.AppendLine("### $section")
            foreach ($item in $groups[$section]) {
                [void]$sb.AppendLine("- $item")
            }
            [void]$sb.AppendLine('')
        }
    }
    return $sb.ToString().TrimEnd()
}

# ── Generate release notes ─────────────────────────────────────────────
# Structure: "What's New" (AI-generated, only when -Agent is passed) on top
# of commit-derived categorized sections (always deterministic).
$releaseNotes = ''
$agentUsed = $false

$sectionNotes = Get-ReleaseNoteSections -Changes $changesText

$whatsNewText = ''
if ($useAgent) {
    Write-Host ""
    Write-Host "Checking for an AI agent to generate the What's New section..." -ForegroundColor DarkGray
    if ($changesText) {
        $whatsNewText = Invoke-ReleaseNotesAgent -Changes $changesText -Version $newTag
        if ($whatsNewText) {
            $agentUsed = $true
            Write-Host "  What's New generated with $($script:ReleaseAgent.Backend)." -ForegroundColor Green
        }
    }
}

if ($agentUsed) {
    $releaseNotes = "## What's New`n`n$whatsNewText`n`n$sectionNotes"
} else {
    $releaseNotes = $sectionNotes
}

if (-not $changesText) {
    Write-Host "  No changes to summarize." -ForegroundColor DarkGray
} else {
    Write-Host ""
    Write-Host "──────────────────────────────────────────────────────────" -ForegroundColor Cyan
    if ($agentUsed) {
        Write-Host "  Release notes (preview) — What's New: AI ($($script:ReleaseAgent.Backend)), sections: commit-derived" -ForegroundColor Cyan
    } else {
        Write-Host "  Release notes (preview) — commit-derived sections" -ForegroundColor Cyan
    }
    Write-Host "──────────────────────────────────────────────────────────" -ForegroundColor Cyan
    Write-Host $releaseNotes
    Write-Host "──────────────────────────────────────────────────────────" -ForegroundColor Cyan
    if (-not $useAgent) {
        Write-Host "  (AI What's New disabled by default — pass -Agent auto to enable.)" -ForegroundColor DarkGray
    } elseif (-not $agentUsed) {
        Write-Host "  (No AI agent available — What's New omitted.)" -ForegroundColor DarkGray
    }
}

# ── Resolve the effective tag message ──────────────────────────────────
# Priority: explicit -message > AI-generated notes > (prompt / lightweight).
$effectiveMessage = $message
if ([string]::IsNullOrWhiteSpace($effectiveMessage) -and $agentUsed) {
    $effectiveMessage = $releaseNotes
}

$tagType = if ([string]::IsNullOrWhiteSpace($effectiveMessage)) { "lightweight" } else { "annotated" }

# ── DRY RUN: preview only ──────────────────────────────────────────────
if ($isDryRun) {
    Write-Host ""
    Write-Host "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━" -ForegroundColor Yellow
    Write-Host "  DRY RUN — nothing was created or pushed" -ForegroundColor Yellow
    Write-Host "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━" -ForegroundColor Yellow
    Write-Host "  Version:       $version"
    Write-Host "  Tag:           $newTag"
    Write-Host "  Tag type:      $tagType"
    Write-Host "  Remote:        $remote"
    if ($existingTag) {
        Write-Host "  Note:          tag '$newTag' already exists (would be overwritten with -Apply -Force)" -ForegroundColor Yellow
    }
    if ($agentUsed) {
        Write-Host "  Release notes: What's New (AI via $($script:ReleaseAgent.Backend)) + commit sections" -ForegroundColor Green
    } else {
        Write-Host "  Release notes: commit-derived sections"
    }
    Write-Host ""
    Write-Host "  Run with -Apply to actually create and push the tag." -ForegroundColor Cyan
    Write-Host "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━" -ForegroundColor Yellow

    # Emit the tag name so monitor-release.ps1 can report what would have
    # been triggered (it detects dry-run separately and will not monitor).
    Write-Output $newTag
    exit 0
}

# ── APPLY: prompt for message if still missing, then create + push ──────
if ([string]::IsNullOrWhiteSpace($effectiveMessage)) {
    Write-Host ""
    $effectiveMessage = Confirm-Step "Enter release message (optional, press Enter to skip)" ''
    $tagType = if ([string]::IsNullOrWhiteSpace($effectiveMessage)) { "lightweight" } else { "annotated" }
}

# Confirm creation
Write-Host ""
$confirm = Confirm-Step "Create and push $tagType tag '$newTag'? (y/n)"
if ($confirm -ne 'y') {
    Write-Host "Cancelled"
    exit 0
}

# Create and push tag
try {
    # Create annotated tag if message provided, otherwise lightweight tag
    if ([string]::IsNullOrWhiteSpace($effectiveMessage)) {
        git tag $newTag
        Write-Host "Created lightweight tag: $newTag"
    } else {
        # `git tag -a -m` defaults to `--cleanup=strip`, which treats every line
        # starting with '#' as a comment and drops it — including the markdown
        # headings ('### Features', '### Fixes', …) of the curated notes. Those
        # headings are what `release.yml` prepends into the GitHub Release body,
        # so v4.16.10 published as one unlabelled bullet list. `whitespace` is
        # `strip` without the comment removal: headings survive, trailing
        # whitespace is still normalized.
        git tag -a $newTag -m $effectiveMessage --cleanup=whitespace
        Write-Host "Created annotated tag: $newTag"
    }

    # Push tag to remote
    git push $remote $newTag
    Write-Host "Successfully pushed tag: $newTag"

    # Try to show GitHub URL
    $remoteUrl = git config --get remote.$remote.url
    if ($remoteUrl -match 'github\.com[:/](.+?)(?:\.git)?$') {
        $repo = $matches[1]
        Write-Host "Release URL: https://github.com/$repo/releases/tag/$newTag"
    }

    Write-Output $newTag

    # Explicit success exit: without this, $LASTEXITCODE is left at whatever the
    # last native command returned (e.g. `git config --get remote.<url>.url` fails
    # with exit 1 when $remote is a URL), and monitor-release.ps1 misreads a
    # successful tag push as a trigger failure.
    exit 0
} catch {
    Write-Error "Failed to create/push tag: $_"
    exit 1
}
