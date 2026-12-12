#!/usr/bin/env node

/**
 * Unified version maintenance script for Browser4.
 *
 * Browser4 uses a SINGLE version number across all modules.  The repo-root
 * VERSION file is the sole source of truth — the CLI (Cargo.toml, package.json)
 * and the backend Maven project (pom.xml) all derive their version from it.
 *
 * Usage:
 *   # Version queries
 *   node bin/version.mjs show              Print project version
 *   node bin/version.mjs show -v           Print version + git metadata
 *
 *   # Version changes
 *   node bin/version.mjs release           Strip -SNAPSHOT / -rc.N for release
 *   node bin/version.mjs bump <part>       Bump major/minor/patch, update pom.xml, commit
 *   node bin/version.mjs bump rc           Create/increment -rc.N candidate (rc.1, rc.2, ...)
 *   node bin/version.mjs bump <part> --dry-run     Show what would change
 *   node bin/version.mjs bump <part> --skip-precheck  Skip publish-status check
 *   node bin/version.mjs auto              Show bump plan (dry-run by default)
 *   node bin/version.mjs auto --dry-run    Same as default (explicit dry-run)
 *   node bin/version.mjs auto --commit     Apply bump, commit, and push
 *
 *   # Full sync (VERSION → pom.xml, Cargo.toml, package.json, Cargo.lock, <tag>)
 *   node bin/version.mjs sync              Sync VERSION to all dependent files
 *   node bin/version.mjs sync --check      Check-only mode (CI, exit 1 if mismatch)
 *   node bin/version.mjs sync --dry-run    Show what would change without applying
 *
 *   # CLI file sync (VERSION → package.json, Cargo.toml, Cargo.lock)
 *   node bin/version.mjs cli show          Print CLI version (VERSION minus -SNAPSHOT)
 *   node bin/version.mjs cli sync          Sync VERSION to CLI-dependent files
 *   node bin/version.mjs cli sync --check  Check-only mode (CI, exit 1 if mismatch)
 *   node bin/version.mjs cli sync --dry-run  Show what would change without applying
 *
 *   # Cross-cutting
 *   node bin/version.mjs check             Full version consistency check
 */

import { execSync } from "child_process";
import { existsSync, readFileSync, readdirSync, writeFileSync } from "fs";
import { dirname, join, relative, resolve } from "path";
import { createInterface } from "readline";
import { fileURLToPath } from "url";

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

const __dirname = resolve(fileURLToPath(import.meta.url), "..");

/** Find the repository root via git, falling back to walking up from this script. */
function getRepoRoot() {
  try {
    return execSync("git rev-parse --show-toplevel", {
      stdio: ["ignore", "pipe", "ignore"],
    })
      .toString()
      .trim();
  } catch {
    let dir = __dirname;
    while (dir !== resolve(dir, "..")) {
      if (existsSync(join(dir, "VERSION"))) return dir;
      dir = resolve(dir, "..");
    }
    console.error("ERROR: Cannot find repository root.");
    process.exit(1);
  }
}

/**
 * Repository root the checks run against.
 *
 * `BROWSER4_VERSION_REPO_ROOT` is a test seam: it points the checks at a
 * fixture tree so `bin/tests/version-mjs.tests.ps1` can prove they catch a
 * drifted pom without touching the real checkout.  Unset (the normal case) it
 * is the git top level.
 */
const REPO_ROOT = process.env.BROWSER4_VERSION_REPO_ROOT
  ? resolve(process.env.BROWSER4_VERSION_REPO_ROOT)
  : getRepoRoot();

function stripSnapshot(version) {
  return version.endsWith("-SNAPSHOT")
    ? version.slice(0, -"-SNAPSHOT".length)
    : version;
}

/** Strip a trailing `-rc.N` prerelease qualifier (case-insensitive). */
function stripRc(version) {
  return version.replace(/-rc\.\d+$/i, "");
}

function parseSemver(version) {
  const m = version.match(/^(\d+)\.(\d+)\.(\d+)(?:-(.+))?$/);
  if (!m) return null;
  const prerelease = m[4] || null;
  const result = {
    major: Number(m[1]),
    minor: Number(m[2]),
    patch: Number(m[3]),
    prerelease,
  };
  // Expose the rc counter for `-rc.N` prereleases (e.g. "-rc.1" → rc = 1)
  // so bump/compare logic can reason about candidate versions.
  if (prerelease) {
    const rcMatch = prerelease.match(/^rc\.(\d+)$/i);
    result.rc = rcMatch ? Number(rcMatch[1]) : null;
  } else {
    result.rc = null;
  }
  return result;
}

/**
 * Compare two prerelease identifiers (the part after "-"), e.g. "rc.1" vs "rc.2".
 * Follows semver precedence: a missing prerelease sorts after any present one;
 * numeric identifiers compare numerically; numeric < alphanumeric; a shorter
 * list sorts lower once all shared identifiers are equal.
 */
function comparePrerelease(a, b) {
  if (a === b) return 0;
  if (a == null) return 1;
  if (b == null) return -1;
  const aIds = a.split(".");
  const bIds = b.split(".");
  const len = Math.max(aIds.length, bIds.length);
  for (let i = 0; i < len; i++) {
    const ai = aIds[i];
    const bi = bIds[i];
    if (ai === undefined) return -1;
    if (bi === undefined) return 1;
    if (ai === bi) continue;
    const aNum = /^\d+$/.test(ai);
    const bNum = /^\d+$/.test(bi);
    if (aNum && bNum) return Number(ai) < Number(bi) ? -1 : 1;
    if (aNum) return -1;
    if (bNum) return 1;
    return ai < bi ? -1 : 1;
  }
  return 0;
}

/**
 * Compare two version strings per semver precedence.
 * Returns -1 (a < b), 0 (a == b), or 1 (a > b). Unparseable input compares equal.
 */
function compareSemver(a, b) {
  const pa = parseSemver(a);
  const pb = parseSemver(b);
  if (!pa || !pb) return 0;
  if (pa.major !== pb.major) return pa.major < pb.major ? -1 : 1;
  if (pa.minor !== pb.minor) return pa.minor < pb.minor ? -1 : 1;
  if (pa.patch !== pb.patch) return pa.patch < pb.patch ? -1 : 1;
  return comparePrerelease(pa.prerelease, pb.prerelease);
}

/**
 * Validate that a version string is a safe semver (X.Y.Z or X.Y.Z-prerelease).
 * Rejects strings with shell metacharacters, whitespace, or unexpected content
 * that could lead to command injection when interpolated into shell commands.
 */
function validateVersion(version) {
  if (!/^[a-zA-Z0-9][a-zA-Z0-9._+-]*$/.test(version)) {
    console.error(
      `ERROR: Version "${version}" contains unexpected characters. ` +
      "Expected format: X.Y.Z or X.Y.Z-prerelease (alphanumeric, dots, hyphens, underscores, plus signs only)."
    );
    process.exit(1);
  }
  // Tighten further: must match semver shape
  if (!/^\d+\.\d+\.\d+(-[a-zA-Z0-9._+-]+)?$/.test(version)) {
    console.error(
      `ERROR: Version "${version}" does not match expected semver format (X.Y.Z or X.Y.Z-prerelease).`
    );
    process.exit(1);
  }
  return version;
}

function readBackendVersion() {
  const path = join(REPO_ROOT, "VERSION");
  if (!existsSync(path)) {
    console.error("ERROR: VERSION file not found at", path);
    process.exit(1);
  }
  return validateVersion(readFileSync(path, "utf-8").trim());
}

function readCliVersion() {
  // The CLI shares the unified project version from the repo-root VERSION file.
  // The -SNAPSHOT suffix is stripped for npm/Cargo semver compatibility.
  return stripSnapshot(readBackendVersion());
}

function getLatestNpmVersion(packageName) {
  try {
    const raw = execSync(`npm view "${packageName}" version --json`, {
      stdio: ["ignore", "pipe", "ignore"],
      timeout: 10_000,
    });
    return JSON.parse(raw.toString().trim());
  } catch {
    return null;
  }
}

function checkVersionBump(published, local) {
  const pub = parseSemver(published);
  const loc = parseSemver(local);
  if (!pub || !loc) return { ok: true };

  // Full semver ordering first: catches "behind" (including rc.1 vs a stable
  // release of the same base) and "identical".
  const cmp = compareSemver(local, published);
  if (cmp < 0) {
    return {
      ok: false,
      reason: `local version ${local} is behind the published version ${published}`,
    };
  }
  if (cmp === 0) {
    return { ok: true, note: `version ${local} is already published` };
  }

  const sameBase =
    loc.major === pub.major && loc.minor === pub.minor && loc.patch === pub.patch;

  // rc candidates: only a +1 increment (rc.N -> rc.N+1) is valid, or
  // finalizing the rc into its stable release (rc.N -> X.Y.Z).
  if (sameBase && pub.rc != null) {
    if (loc.rc != null) {
      if (loc.rc === pub.rc + 1) return { ok: true };
      if (loc.rc > pub.rc) {
        return {
          ok: false,
          reason: `version bump from ${published} to ${local} skips rc versions (expected -rc.${pub.rc + 1})`,
        };
      }
      return {
        ok: false,
        reason: `version bump from ${published} to ${local} is not a forward rc increment`,
      };
    }
    // published is rc, local is the stable release of the same base.
    return { ok: true };
  }

  if (loc.major === pub.major && loc.minor === pub.minor && loc.patch === pub.patch + 1) {
    return { ok: true };
  }
  if (loc.major === pub.major && loc.minor === pub.minor + 1 && loc.patch === 0) {
    return { ok: true };
  }
  return {
    ok: false,
    reason: `version bump from ${published} to ${local} is neither a patch nor a minor increment`,
  };
}

/** Bump a semver version string by the given part. */
function bumpSemverPart(version, part) {
  const parsed = parseSemver(version);
  if (!parsed) return null;
  let { major, minor, patch } = parsed;
  switch (part) {
    case "major": major++; minor = 0; patch = 0; break;
    case "minor": minor++; patch = 0; break;
    case "patch": patch++; break;
    default: return null;
  }
  return `${major}.${minor}.${patch}`;
}

/** Bump to (or increment) an `-rc.N` prerelease of the given version. */
function bumpRc(version) {
  const parsed = parseSemver(version);
  if (!parsed) return null;
  const base = `${parsed.major}.${parsed.minor}.${parsed.patch}`;
  return `${base}-rc.${parsed.rc != null ? parsed.rc + 1 : 1}`;
}

/**
 * Check if there are any changes under cli/ since the last release.
 *
 * "Since last release" means: all changes on the current branch vs the base
 * branch (origin/main or origin/master), PLUS any uncommitted work (staged
 * or unstaged).
 */
function hasCliChanges() {
  try {
    const baseBranch = getBaseBranch();
    const parts = [];

    // Committed changes on this branch vs base
    if (baseBranch) {
      try {
        const branchDiff = execSync(
          `git diff --name-only ${baseBranch}..HEAD -- cli/`,
          { cwd: REPO_ROOT, stdio: ["ignore", "pipe", "ignore"] }
        ).toString().trim();
        if (branchDiff) parts.push(branchDiff);
      } catch { /* ignore */ }
    }

    // Unstaged changes
    try {
      const unstaged = execSync("git diff --name-only -- cli/", {
        cwd: REPO_ROOT, stdio: ["ignore", "pipe", "ignore"],
      }).toString().trim();
      if (unstaged) parts.push(unstaged);
    } catch { /* ignore */ }

    // Staged changes
    try {
      const staged = execSync("git diff --cached --name-only -- cli/", {
        cwd: REPO_ROOT, stdio: ["ignore", "pipe", "ignore"],
      }).toString().trim();
      if (staged) parts.push(staged);
    } catch { /* ignore */ }

    const allChanges = parts
      .flatMap((s) => s.split("\n"))
      .filter(Boolean);

    return allChanges.length > 0;
  } catch {
    return false;
  }
}

/** Walk dir up to maxDepth finding files named `targetName`. */
function findFiles(dir, targetName, maxDepth) {
  const results = [];
  const walk = (current, depth) => {
    if (depth > maxDepth) return;
    let entries;
    try {
      entries = readdirSync(current, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      const full = join(current, entry.name);
      if (entry.isDirectory()) {
        // Skip well-known non-source directories.  Hidden directories are
        // skipped too: git worktrees (.claude/worktrees/...) and tool caches
        // hold full checkouts that would otherwise be scanned as duplicates.
        if (entry.name === "node_modules" || entry.name === "target" || entry.name.startsWith(".")) continue;
        walk(full, depth + 1);
      } else if (entry.isFile() && entry.name === targetName) {
        results.push(full);
      }
    }
  };
  walk(dir, 0);
  return results;
}

/** Print a message using the maintenance check result format. */
function checkItem(label, status, message) {
  const icon = status === "passed" ? "✓" : status === "failed" ? "✗" : status === "error" ? "‼" : "○";
  console.log(`  ${icon} ${label}: ${message}`);
  return status;
}

// ---------------------------------------------------------------------------
// Subcommand: show (backend version)
// ---------------------------------------------------------------------------

function cmdShow(args) {
  const verbose = args.includes("-v") || args.includes("--verbose");

  if (verbose) {
    const version = readBackendVersion();
    let hash = "", branch = "", date = "";
    try {
      hash = execSync("git rev-parse --short=7 HEAD", {
        stdio: ["ignore", "pipe", "ignore"],
      }).toString().trim();
    } catch { /* ignore */ }
    try {
      branch = execSync("git rev-parse --abbrev-ref HEAD", {
        stdio: ["ignore", "pipe", "ignore"],
      }).toString().trim();
    } catch { /* ignore */ }
    try {
      date = execSync("git log -1 --pretty=%ad --date=short", {
        stdio: ["ignore", "pipe", "ignore"],
      }).toString().trim();
    } catch { /* ignore */ }
    console.log(`v${version} ${hash} ${branch} ${date}`);
  } else {
    console.log(`v${readBackendVersion()}`);
  }
}

// ---------------------------------------------------------------------------
// Subcommand: cli (CLI version operations)
// ---------------------------------------------------------------------------

function cmdCli(args) {
  if (args.length === 0 || args[0] === "-h" || args[0] === "--help") {
    console.log("CLI version commands (source: repo-root VERSION):");
    console.log("  cli show          Print CLI version (VERSION minus -SNAPSHOT)");
    console.log("  cli sync          Sync VERSION → package.json, Cargo.toml, Cargo.lock");
    console.log("  cli sync --check  Check-only mode (exit 1 if anything is out of sync)");
    console.log("  cli sync --dry-run  Show what would change without applying");
    process.exit(0);
  }

  const sub = args[0];
  const rest = args.slice(1);

  switch (sub) {
    case "show":
      console.log(readCliVersion());
      break;
    case "sync":
      cmdCliSync(rest);
      break;
    default:
      console.error(`Unknown CLI command: cli ${sub}`);
      console.error("Available: cli show, cli sync");
      process.exit(1);
  }
}

// ---------------------------------------------------------------------------
// Subcommand: cli sync
// ---------------------------------------------------------------------------

function cmdCliSync(args) {
  const checkOnly = args.includes("--check");
  const dryRun = args.includes("--dry-run");
  const pkgName = "browser4-cli";

  if (checkOnly && dryRun) {
    console.error("ERROR: --check and --dry-run are mutually exclusive");
    process.exit(1);
  }

  // 1. Read the unified version (CLI = VERSION minus -SNAPSHOT)
  const version = readCliVersion();
  if (checkOnly) console.log(`VERSION (CLI): ${version}`);
  if (dryRun) console.log(`VERSION (CLI): ${version}`);

  // 2. Compare against latest published npm version
  const publishedVersion = getLatestNpmVersion(pkgName);
  if (publishedVersion) {
    console.log(`Latest published: ${pkgName}@${publishedVersion}`);
    const bump = checkVersionBump(publishedVersion, version);
    if (!bump.ok) {
      console.warn(`\x1b[33mWARNING: ${bump.reason}\x1b[0m`);
    } else if (bump.note) {
      console.log(`  (${bump.note})`);
    }
  } else {
    console.log(`Latest published: (not found — package may not be published yet)`);
  }

  // 3. Sync cli/package.json
  const packageJsonPath = join(REPO_ROOT, "cli", "package.json");
  const packageJson = JSON.parse(readFileSync(packageJsonPath, "utf-8"));
  if (!packageJson.version) {
    console.error("ERROR: cli/package.json does not contain a version field.");
    process.exit(1);
  }
  // Track CLI-file drift separately from process.exitCode: an earlier check in
  // the same run may already have failed (e.g. a pom version), and reporting
  // that as "CLI files out of sync" sends the reader to the wrong fix.
  let cliFilesInSync = true;
  if (packageJson.version !== version) {
    if (checkOnly) {
      console.error(`MISMATCH: cli/package.json version is "${packageJson.version}", expected "${version}"`);
      process.exitCode = 1;
      cliFilesInSync = false;
    } else if (dryRun) {
      console.log(`  [DRY-RUN] cli/package.json: ${packageJson.version} -> ${version}`);
    } else {
      const old = packageJson.version;
      packageJson.version = version;
      writeFileSync(packageJsonPath, JSON.stringify(packageJson, null, 2) + "\n");
      console.log(`  Updated cli/package.json: ${old} -> ${version}`);
    }
  } else {
    if (!checkOnly) console.log(`  cli/package.json already up to date`);
  }

  // 4. Sync cli/browser4-cli/Cargo.toml
  const cargoDir = join(REPO_ROOT, "cli", "browser4-cli");
  const cargoTomlPath = join(cargoDir, "Cargo.toml");
  let cargoToml = readFileSync(cargoTomlPath, "utf-8");
  const cargoVersionRegex = /^version\s*=\s*"[^"]*"/m;
  const cargoMatch = cargoToml.match(cargoVersionRegex);
  if (!cargoMatch) {
    console.error("ERROR: Could not find version field in Cargo.toml");
    process.exit(1);
  }
  const cargoVersion = cargoMatch[0].match(/"([^"]*)"/)[1];
  let cargoChanged = false;
  if (cargoVersion !== version) {
    if (checkOnly) {
      console.error(`MISMATCH: cli/browser4-cli/Cargo.toml version is "${cargoVersion}", expected "${version}"`);
      process.exitCode = 1;
      cliFilesInSync = false;
    } else if (dryRun) {
      console.log(`  [DRY-RUN] cli/browser4-cli/Cargo.toml: ${cargoVersion} -> ${version}`);
      cargoChanged = true;
    } else {
      cargoToml = cargoToml.replace(cargoVersionRegex, `version = "${version}"`);
      writeFileSync(cargoTomlPath, cargoToml);
      console.log(`  Updated cli/browser4-cli/Cargo.toml: ${cargoVersion} -> ${version}`);
      cargoChanged = true;
    }
  } else {
    if (!checkOnly) console.log(`  cli/browser4-cli/Cargo.toml already up to date`);
  }

  // 5. Update Cargo.lock (sync mode only, when Cargo.toml changed)
  if (!checkOnly && !dryRun && cargoChanged) {
    updateCargoLock(cargoDir, cargoVersion, version);
  } else if (dryRun && cargoChanged) {
    console.log("  [DRY-RUN] Would update Cargo.lock");
  }

  // 6. Report
  if (checkOnly) {
    if (!cliFilesInSync) {
      console.error("\nVersion mismatch detected! Run 'node bin/version.mjs cli sync' to fix.");
    } else {
      console.log(`\nAll CLI files in sync with VERSION: ${version}`);
    }
  } else if (dryRun) {
    console.log(`\n========== DRY-RUN ==========`);
    console.log("No changes were made.");
  } else {
    console.log(`\nVersion sync complete: ${pkgName}@${version}`);
  }
}

function updateCargoLock(cargoDir, oldVersion, newVersion) {
  let lockUpdated = false;
  try {
    execSync("cargo update -p browser4-cli --offline", { cwd: cargoDir, stdio: "pipe" });
    console.log("  Updated Cargo.lock");
    lockUpdated = true;
  } catch {
    try {
      execSync("cargo update -p browser4-cli", { cwd: cargoDir, stdio: "pipe" });
      console.log("  Updated Cargo.lock");
      lockUpdated = true;
    } catch (e) {
      console.error(`  Warning: Could not update Cargo.lock via cargo: ${e.message}`);
    }
  }
  if (!lockUpdated) {
    const cargoLockPath = join(cargoDir, "Cargo.lock");
    try {
      let lockContent = readFileSync(cargoLockPath, "utf-8");
      const lockPkgRegex = new RegExp(
        `(\\[\\[package\\]\\][\\r\\n]+\\s*name\\s*=\\s*"browser4-cli"[\\r\\n]+\\s*version\\s*=\\s*)"[^"]*"`,
        "m"
      );
      if (lockPkgRegex.test(lockContent)) {
        lockContent = lockContent.replace(lockPkgRegex, `$1"${newVersion}"`);
        writeFileSync(cargoLockPath, lockContent);
        console.log(`  Updated Cargo.lock directly: ${oldVersion} -> ${newVersion}`);
      } else {
        console.error("  Warning: Could not find browser4-cli entry in Cargo.lock");
      }
    } catch (e2) {
      console.error(`  Warning: Could not update Cargo.lock directly: ${e2.message}`);
    }
  }
}

// ---------------------------------------------------------------------------
// Subcommand: sync (sync VERSION → all project files)
// ---------------------------------------------------------------------------

function cmdSync(args) {
  const checkOnly = args.includes("--check");
  const dryRun = args.includes("--dry-run");

  if (checkOnly && dryRun) {
    console.error("ERROR: --check and --dry-run are mutually exclusive");
    process.exit(1);
  }

  const version = readBackendVersion();
  const cliVersion = stripSnapshot(version);

  if (checkOnly) {
    console.log(`VERSION: ${version}`);
  } else if (dryRun) {
    console.log(`VERSION: ${version}`);
    console.log("========== DRY-RUN MODE ==========");
    console.log("No changes will be made.\n");
  }

  // ── 1. Maven pom.xml files ──────────────────────────────────────────
  // The PDK BOM property is repaired *before* Maven runs: versions:set must
  // be able to build the model, and a stale pin makes the PDK's own
  // dependencyManagement import an unresolvable BOM, so the whole reactor
  // fails to load (`Non-resolvable import POM: browser4-pdk-bom:...`).
  if (!checkOnly) {
    if (dryRun) {
      for (const pomPath of findFiles(REPO_ROOT, "pom.xml", 8)) {
        const match = readFileSync(pomPath, "utf-8").match(
          /<browser4\.pdk\.bom\.version>([^<]*)<\/browser4\.pdk\.bom\.version>/
        );
        if (match && match[1].trim() !== version) {
          console.log(
            `  [DRY-RUN] ${relative(REPO_ROOT, pomPath)} browser4.pdk.bom.version: ${match[1].trim()} -> ${version}`
          );
        }
      }
    } else {
      setPdkBomVersionProperty(version);
    }
  }

  if (!checkOnly) {
    if (!dryRun) {
      // versions:set also rewrites the plugin poms and every pin on a plugin
      // artifact; snapshot them so they can be put back unchanged.
      const lockedPluginState = captureLockedPluginState();
      const isWindows = process.platform === "win32";
      const mvnCmd = isWindows ? join(REPO_ROOT, "mvnw.cmd") : join(REPO_ROOT, "mvnw");
      const mvnArgs = [
        "versions:set",
        `-DnewVersion=${version}`,
        "-DprocessAllModules",
        "-DgenerateBackupPoms=false",
      ];
      try {
        if (isWindows) {
          execSync(`cmd /c "${mvnCmd}" ${mvnArgs.join(" ")}`, {
            cwd: REPO_ROOT,
            stdio: "inherit",
          });
        } else {
          execSync(`"${mvnCmd}" ${mvnArgs.join(" ")}`, {
            cwd: REPO_ROOT,
            stdio: "inherit",
          });
        }
        console.log("  Synced all pom.xml files to " + version);
        restoreLockedPluginVersions(lockedPluginState);
      } catch (e) {
        console.error("ERROR: Maven versions:set failed:", e.message);
        process.exit(1);
      }
    } else {
      console.log("  [DRY-RUN] mvnw versions:set -DnewVersion=" + version + " -DprocessAllModules -DgenerateBackupPoms=false");
      console.log("  [DRY-RUN] keep the locked plugin versions under browser4-plugins/ unchanged");
    }
  } else {
    // --check: verify all pom.xml files match VERSION
    checkAllPomVersions(version);
  }

  // ── 2. Root pom.xml <tag> ───────────────────────────────────────────
  const pomXmlPath = join(REPO_ROOT, "pom.xml");
  const expectedTag = `v${cliVersion}`;
  if (existsSync(pomXmlPath)) {
    let pomContent = readFileSync(pomXmlPath, "utf-8");
    const tagMatch = pomContent.match(/<tag>([^<]*)<\/tag>/);
    if (tagMatch) {
      const currentTag = tagMatch[1];
      if (currentTag !== expectedTag) {
        if (checkOnly) {
          checkItem("pom.xml <tag>", "failed", `${currentTag} (expected ${expectedTag})`);
          process.exitCode = 1;
        } else if (!dryRun) {
          pomContent = pomContent.replace(
            new RegExp(`<tag>${escapeRegex(currentTag)}</tag>`),
            `<tag>${expectedTag}</tag>`
          );
          writeFileSync(pomXmlPath, pomContent);
          console.log(`  Updated pom.xml <tag>: ${currentTag} -> ${expectedTag}`);
        } else {
          console.log(`  [DRY-RUN] pom.xml <tag>: ${currentTag} -> ${expectedTag}`);
        }
      } else {
        if (checkOnly) {
          checkItem("pom.xml <tag>", "passed", currentTag);
        } else if (!dryRun) {
          console.log(`  pom.xml <tag> already up to date (${currentTag})`);
        }
      }
    } else if (checkOnly) {
      checkItem("pom.xml <tag>", "error", "Cannot find <tag> in pom.xml");
      process.exitCode = 1;
    }
  }

  // ── 3. CLI files (package.json, Cargo.toml, Cargo.lock) ────────────
  if (checkOnly) {
    cmdCliSync(["--check"]);
  } else if (dryRun) {
    cmdCliSync(["--dry-run"]);
  } else {
    cmdCliSync([]);
  }

  // ── Report ──────────────────────────────────────────────────────────
  if (checkOnly) {
    if (process.exitCode === 1) {
      console.error("\nVersion mismatch detected! Run 'node bin/version.mjs sync' to fix.");
    } else {
      console.log(`\nAll versions in sync with VERSION: ${version}`);
    }
  } else if (dryRun) {
    console.log("\n========== END DRY-RUN ==========");
    console.log("No changes were made.");
  } else {
    console.log(`\nFull sync complete. All files match VERSION: ${version}`);
  }
}

/** Escape special regex characters in a string. */
function escapeRegex(str) {
  return str.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/**
 * Update the root pom.xml SCM <tag> to `expectedTag`, reading the current
 * value first so a drifted tag (e.g. one that accidentally gained a
 * "-SNAPSHOT" suffix) can never silently fail to update. Mirrors cmdSync's
 * robust approach; warns instead of silently no-oping when no <tag> exists.
 */
function setPomTag(expectedTag) {
  const pomXmlPath = join(REPO_ROOT, "pom.xml");
  if (!existsSync(pomXmlPath)) {
    console.warn("  Warning: root pom.xml not found; <tag> not updated.");
    return false;
  }
  let pomContent = readFileSync(pomXmlPath, "utf-8");
  const tagMatch = pomContent.match(/<tag>([^<]*)<\/tag>/);
  if (!tagMatch) {
    console.warn("  Warning: could not find <tag> in root pom.xml; leaving it unchanged.");
    return false;
  }
  const currentTag = tagMatch[1];
  if (currentTag === expectedTag) {
    console.log(`  pom.xml <tag> already up to date (${currentTag})`);
    return true;
  }
  pomContent = pomContent.replace(
    new RegExp(`<tag>${escapeRegex(currentTag)}</tag>`),
    `<tag>${expectedTag}</tag>`
  );
  writeFileSync(pomXmlPath, pomContent);
  console.log(`  Updated pom.xml <tag>: ${currentTag} -> ${expectedTag}`);
  return true;
}

/**
 * Rewrite the `<browser4.pdk.bom.version>` property in every pom that pins it.
 *
 * `mvn versions:set` rewrites <version> elements only, so this property kept
 * the previous SNAPSHOT after a bump and the Docker build failed with
 *   Non-resolvable import POM: ai.platon.pulsar:browser4-pdk-bom:pom:<old>-SNAPSHOT
 * (v4.17.3, 2026-12-03; the same drift was patched by hand for v4.17.1 and
 * v4.17.2).  Keeping the bump and the check in one tool is what stops a green
 * `version.mjs check` from shipping a red release.
 *
 * Returns the list of rewritten files (empty when everything was current).
 */
function setPdkBomVersionProperty(newVersion) {
  const pattern = /<browser4\.pdk\.bom\.version>([^<]*)<\/browser4\.pdk\.bom\.version>/;
  const rewritten = [];
  for (const pomPath of findFiles(REPO_ROOT, "pom.xml", 8)) {
    const content = readFileSync(pomPath, "utf-8");
    const match = content.match(pattern);
    if (!match) continue;
    const current = match[1].trim();
    if (current === newVersion) continue;
    writeFileSync(
      pomPath,
      content.replace(
        pattern,
        `<browser4.pdk.bom.version>${newVersion}</browser4.pdk.bom.version>`
      )
    );
    const rel = relative(REPO_ROOT, pomPath);
    console.log(`  Updated ${rel} browser4.pdk.bom.version: ${current} -> ${newVersion}`);
    rewritten.push(rel);
  }
  if (rewritten.length === 0) {
    console.log("  No pom pins browser4.pdk.bom.version; nothing to sync.");
  }
  return rewritten;
}

/**
 * Tags that end a pom's project header.  `<groupId>/<artifactId>/<version>`
 * must appear before the first of them; anything after is a dependency, a
 * plugin or a property whose `<version>` has nothing to do with the project
 * version (e.g. `<version>${kotlin.version}</version>` inside <dependencies>).
 */
const POM_HEADER_END =
  /<(name|description|packaging|url|inceptionYear|organization|licenses|developers|contributors|properties|dependencies|dependencyManagement|build|profiles|modules|repositories|pluginRepositories|reporting|distributionManagement|scm|issueManagement|ciManagement|mailingLists)>/;

/**
 * Read the facts the version checks need from a pom.xml:
 *   { relPath, artifactId, version, parent, modules }
 *
 * `version` is the pom's *own* project <version>; it is null for a module pom
 * that inherits its version — the normal case here, and precisely why a drifted
 * `<parent><version>` cannot be caught by looking at the project version alone.
 */
function readPomFacts(pomPath) {
  const content = readFileSync(pomPath, "utf-8");
  const first = (block, tag) => {
    const m = block.match(new RegExp(`<${tag}>([^<]+)</${tag}>`));
    return m ? m[1].trim() : null;
  };
  const parentMatch = content.match(/<parent>([\s\S]*?)<\/parent>/);
  const parentBlock = parentMatch ? parentMatch[1] : "";
  const afterParent = parentMatch
    ? content.slice(parentMatch.index + parentMatch[0].length)
    : content;
  const header = afterParent.split(POM_HEADER_END)[0];

  let parent = null;
  if (parentMatch) {
    const relativePathMatch = parentBlock.match(/<relativePath>([^<]*)<\/relativePath>/);
    parent = {
      groupId: first(parentBlock, "groupId"),
      artifactId: first(parentBlock, "artifactId"),
      version: first(parentBlock, "version"),
      relativePath: relativePathMatch ? relativePathMatch[1].trim() : null,
    };
  }

  const modules = [...content.matchAll(/<module>([^<]+)<\/module>/g)].map((m) => m[1].trim());

  // Explicit versions pinned on in-repo artifacts (a BOM, or a stray
  // dependencyManagement entry). Property placeholders are resolved by Maven
  // from the project version and cannot drift here.
  const dependencyVersions = [...content.matchAll(/<dependency>([\s\S]*?)<\/dependency>/g)]
    .map((m) => ({
      groupId: first(m[1], "groupId"),
      artifactId: first(m[1], "artifactId"),
      version: first(m[1], "version"),
    }))
    .filter(
      (d) =>
        d.groupId &&
        d.groupId.startsWith("ai.platon") &&
        d.artifactId &&
        d.version &&
        !d.version.includes("${")
    );

  // The one <properties> entry that pins an in-repo artifact version.
  // browser4-pdk's pom imports its own BOM through this property instead of
  // ${project.version} (Maven interpolates that against the child plugin), and
  // `mvn versions:set` rewrites <version> elements — never properties. Left
  // stale it makes the Docker build import a BOM coordinate that does not
  // exist; that is how the v4.17.3 release died on 2026-12-03, and the same
  // drift had to be patched by hand for v4.17.1 and v4.17.2.
  const propertiesBlock = (content.match(/<properties>([\s\S]*?)<\/properties>/) || ["", ""])[1];
  const pdkBomVersion = first(propertiesBlock, "browser4.pdk.bom.version");

  return {
    relPath: relative(REPO_ROOT, pomPath),
    artifactId: first(header, "artifactId"),
    version: first(header, "version"),
    parent,
    modules,
    dependencyVersions,
    pdkBomVersion,
  };
}

/** Read the project <version> from a pom.xml (skipping any <parent> block). */
function readPomProjectVersion(pomPath) {
  return readPomFacts(pomPath).version;
}

/** Directory whose modules pin their own artifact version. */
const LOCKED_PLUGIN_TREE = "browser4-plugins";

/**
 * A plugin module owns its version: `browser4-plugins/<module>/pom.xml` ships
 * on its own cadence, so a repo version bump must not move it.  Every module in
 * that tree that declares its own <version> is such a plugin.
 */
function isLockedPluginRelPath(relPath) {
  return relPath.split(/[\\/]/)[0] === LOCKED_PLUGIN_TREE;
}

/**
 * Locked plugin artifacts and the version each one pins: artifactId → version.
 *
 * The pin is what `version.mjs check` compares dependency pins against and what
 * the bump restores afterwards.  A repo version bump used to move every plugin
 * (and every pin on it) even when the plugin code had not changed — v4.17.4 →
 * v4.17.6 republished all 17 plugins, which is exactly what the "Locked plugin
 * version" comment in each plugin pom promises not to happen.
 */
function readLockedPluginVersions(facts = collectReactorPoms() || []) {
  const locked = new Map();
  for (const f of facts) {
    if (f.version !== null && f.artifactId && isLockedPluginRelPath(f.relPath)) {
      locked.set(f.artifactId, f.version);
    }
  }
  return locked;
}

/**
 * Snapshot everything a global version rewrite must leave alone:
 *   1. each locked plugin's own <version>;
 *   2. every literal pin on a locked plugin artifact — root dependencyManagement
 *      entries, the PDK BOM, test-scope pins.
 *
 * `mvn versions:set -DprocessAllModules` rewrites both (it also updates
 * dependency/dependencyManagement versions of reactor artifacts), and the
 * post-release bump in monitor-release.ps1 replaces the version string in every
 * tracked pom.  Callers take this snapshot first and restore it afterwards.
 */
function captureLockedPluginState() {
  const facts = collectReactorPoms() || [];
  const locked = readLockedPluginVersions(facts);
  const ownVersions = facts
    .filter((f) => f.version !== null && isLockedPluginRelPath(f.relPath))
    .map((f) => ({ relPath: f.relPath, version: f.version }));
  const pins = [];
  for (const f of facts) {
    for (const d of f.dependencyVersions || []) {
      if (locked.has(d.artifactId)) {
        pins.push({ relPath: f.relPath, artifactId: d.artifactId, version: d.version });
      }
    }
  }
  return { ownVersions, pins };
}

/**
 * Rewrite a pom's own project <version> — the header one after <parent> —
 * leaving parent and dependency <version> elements alone.
 *
 * Returns true when the file was rewritten.
 */
function setPomOwnVersion(pomPath, version) {
  const content = readFileSync(pomPath, "utf-8");
  const parentMatch = content.match(/<parent>[\s\S]*?<\/parent>/);
  const headerStart = parentMatch ? parentMatch.index + parentMatch[0].length : 0;
  const afterParent = content.slice(headerStart);
  const headerEnd = afterParent.search(POM_HEADER_END);
  const header = headerEnd === -1 ? afterParent : afterParent.slice(0, headerEnd);
  const current = header.match(/<version>([^<]*)<\/version>/);
  if (!current || current[1] === version) return false;
  const updatedHeader = header.replace(current[0], `<version>${version}</version>`);
  writeFileSync(
    pomPath,
    content.slice(0, headerStart) +
      updatedHeader +
      (headerEnd === -1 ? "" : afterParent.slice(headerEnd))
  );
  return true;
}

/**
 * Rewrite the literal <version> of a <dependency> (or dependencyManagement
 * entry) on `artifactId` back to `version`.  Returns true when it changed.
 */
function restorePomDependencyPin(pomPath, artifactId, version) {
  const content = readFileSync(pomPath, "utf-8");
  const artifactPattern = new RegExp(`<artifactId>${escapeRegex(artifactId)}</artifactId>`);
  let changed = false;
  const updated = content.replace(/<dependency>[\s\S]*?<\/dependency>/g, (block) => {
    if (!artifactPattern.test(block)) return block;
    const current = block.match(/<version>([^<]*)<\/version>/);
    if (!current || current[1] === version) return block;
    changed = true;
    return block.replace(/<version>[^<]*<\/version>/, `<version>${version}</version>`);
  });
  if (changed) writeFileSync(pomPath, updated);
  return changed;
}

/** True when a version is a released (non-`-SNAPSHOT`) coordinate. */
function isFinalVersion(version) {
  return !String(version).endsWith("-SNAPSHOT");
}

/**
 * Locked state a *release* may keep pinned: only versions that are already
 * final (no `-SNAPSHOT`).
 *
 * `release` is the one rewrite that finalizes the project version
 * (`4.17.6-SNAPSHOT` -> `4.17.6`).  A locked plugin version that is itself a
 * SNAPSHOT is not a released coordinate: it is the repo's own snapshot that a
 * previous bump happened to move, and putting it back would leave
 * `4.17.6-SNAPSHOT` plugin jars inside a `4.17.6` reactor.  A plugin also
 * cannot be published as a SNAPSHOT by a release run.  Such versions are
 * finalized with everything else; only plugins that already carry a final
 * version (their own release) and the pins pointing at them stay pinned.
 */
function releaseLockedPluginState(state) {
  return {
    ownVersions: state.ownVersions.filter((entry) => isFinalVersion(entry.version)),
    pins: state.pins.filter((entry) => isFinalVersion(entry.version)),
  };
}

/** The locked plugin versions (and pins) a release has to finalize. */
function snapshotLockedPluginState(state) {
  return {
    ownVersions: state.ownVersions.filter((entry) => !isFinalVersion(entry.version)),
    pins: state.pins.filter((entry) => !isFinalVersion(entry.version)),
  };
}

/**
 * Rewrite every still-snapshot locked plugin version (and pin on it) to the
 * release version.
 *
 * The blanket string replacement in `cmdRelease` already does this when VERSION
 * changes, but running it again makes `release` idempotent: a tree that is
 * already on `4.17.6` but still carries a `4.17.6-SNAPSHOT` plugin (the state
 * the v4.17.6 tag was in) is repaired instead of failing the reactor assert.
 */
function finalizeSnapshotLockedVersions(state, releaseVersion) {
  const finalized = [];
  for (const { relPath, version } of state.ownVersions) {
    try {
      if (setPomOwnVersion(join(REPO_ROOT, relPath), releaseVersion)) {
        finalized.push(`${relPath}: ${version} -> ${releaseVersion}`);
      }
    } catch (e) {
      console.error(`WARNING: could not finalize ${relPath} (${version}): ${e.message}`);
    }
  }
  for (const { relPath, artifactId, version } of state.pins) {
    try {
      if (restorePomDependencyPin(join(REPO_ROOT, relPath), artifactId, releaseVersion)) {
        finalized.push(`${relPath} pin ${artifactId}: ${version} -> ${releaseVersion}`);
      }
    } catch (e) {
      console.error(
        `WARNING: could not finalize the ${artifactId} pin in ${relPath}: ${e.message}`
      );
    }
  }
  return finalized;
}

/**
 * Fail loudly when a release rewrite still leaves a SNAPSHOT version in the
 * reactor.  Mixing `X.Y.Z` artifacts with `X.Y.Z-SNAPSHOT` ones in one release
 * build is exactly the inconsistency that made the v4.17.3/v4.17.6 release
 * Maven reactor fail to load; catching it here reports the offending pom
 * instead of a downstream resolver error.
 */
function assertNoSnapshotReactorVersions(releaseVersion) {
  const offenders = [];
  for (const fact of collectReactorPoms() || []) {
    if (fact.version && fact.version.endsWith("-SNAPSHOT")) {
      offenders.push(`${fact.relPath}: own version ${fact.version}`);
    }
    if (fact.parent && fact.parent.version && fact.parent.version.endsWith("-SNAPSHOT")) {
      offenders.push(`${fact.relPath}: parent ${fact.parent.artifactId} ${fact.parent.version}`);
    }
  }
  if (offenders.length > 0) {
    console.error(
      `ERROR: release ${releaseVersion} still has SNAPSHOT versions in the reactor:`
    );
    for (const line of offenders) {
      console.error(`  ${line}`);
    }
    console.error(
      "A release build must contain only final versions; fix the version rewrite before tagging."
    );
    process.exit(1);
  }
}

/**
 * Put the pinned plugin state back after a global rewrite.
 *
 * Returns the list of rewrites performed (empty when everything already
 * matched), so callers can report what stayed pinned.
 */
function restoreLockedPluginVersions(state) {
  const restored = [];
  for (const { relPath, version } of state.ownVersions) {
    try {
      if (setPomOwnVersion(join(REPO_ROOT, relPath), version)) {
        restored.push(`${relPath} = ${version}`);
      }
    } catch (e) {
      console.error(`WARNING: could not keep ${relPath} pinned at ${version}: ${e.message}`);
    }
  }
  for (const { relPath, artifactId, version } of state.pins) {
    try {
      if (restorePomDependencyPin(join(REPO_ROOT, relPath), artifactId, version)) {
        restored.push(`${relPath} pin ${artifactId}:${version}`);
      }
    } catch (e) {
      console.error(`WARNING: could not keep the ${artifactId} pin in ${relPath}: ${e.message}`);
    }
  }
  if (restored.length > 0) {
    console.log(`  Kept ${restored.length} locked plugin version reference(s) pinned:`);
    for (const line of restored) console.log(`    ${line}`);
  }
  return restored;
}

/**
 * Walk the Maven reactor from the root pom through its <modules> and return
 * the facts of every pom that actually takes part in the build.
 *
 * Only reactor poms are version-checked: template poms under
 * `archetype-resources/`, generated samples in `docs-dev/`, and other stray
 * checkouts are not built by Maven and legitimately carry unrelated versions
 * (placeholders such as `${browser4-version}`, or a plugin sample's own number).
 * Returns null when the root pom is missing.
 */
function collectReactorPoms() {
  const rootPomPath = join(REPO_ROOT, "pom.xml");
  if (!existsSync(rootPomPath)) return null;

  const seen = new Map();
  const queue = [rootPomPath];
  while (queue.length > 0) {
    const pomPath = resolve(queue.shift());
    if (seen.has(pomPath)) continue;
    const facts = readPomFacts(pomPath);
    seen.set(pomPath, facts);
    for (const modulePath of facts.modules) {
      const childPom = resolve(dirname(pomPath), modulePath, "pom.xml");
      if (existsSync(childPom)) queue.push(childPom);
    }
  }
  return [...seen.values()];
}

/**
 * Check the project version of every reactor pom against `expectedVersion`.
 *
 * Returns `{ facts, problems }`, where `problems` is a list of
 * `{ relPath, message }` (empty when everything agrees).  Both version
 * locations are checked, because a module pom usually carries no <version> of
 * its own and inherits it from its parent:
 *
 *   1. an own <version> (root pom, aggregators) must equal expectedVersion;
 *   2. a <parent><version> whose parent is an in-repo module must equal
 *      expectedVersion.  A stale parent version makes Maven build that module
 *      under the *old* version, so a sibling depending on `${project.version}`
 *      fails with "Could not find artifact ...:jar:<expectedVersion>" even
 *      though the module is right there in the reactor.
 *   3. an explicit <version> pinned on an in-repo artifact (the PDK BOM, a
 *      leftover dependencyManagement entry) must equal expectedVersion.  The
 *      same drift reached the Docker build this way: browser4-pdk-bom still
 *      pinned the behavior artifacts at 4.16.1-SNAPSHOT, and every plugin
 *      inheriting that BOM resolved the old version.
 *   4. a <properties> entry that pins the PDK BOM version
 *      (browser4.pdk.bom.version) must equal expectedVersion — `mvn
 *      versions:set` does not rewrite properties, so it is the one version
 *      that survives a bump unchanged.
 *
 * External parents (e.g. the upstream pulsar parent) are not versioned here —
 * they follow the parent BOM.
 */
function checkPomVersions(expectedVersion) {
  const facts = collectReactorPoms() || findFiles(REPO_ROOT, "pom.xml", 8).map(readPomFacts);
  const inRepoArtifacts = new Set(facts.map((f) => f.artifactId).filter(Boolean));
  const problems = [];

  // Plugins under browser4-plugins/ ship to Maven Central on their own
  // cadence — their <version> pins are intentionally decoupled from the
  // host repo's version.  The comment at the top of each plugin pom says
  // "Locked plugin version; does not follow repo version bumps."  We still
  // verify they resolve their parent (browser4-pdk) at the current version,
  // but we do not flag the plugin's own <version> element.
  const lockedPluginRelPaths = new Set(
    facts.filter((f) => isLockedPluginRelPath(f.relPath)).map((f) => f.relPath)
  );

  // Anything that *depends* on a locked plugin must pin the plugin's own
  // version (e.g. `browser4-swarm:4.14.3` in browser4-rest-tests): that is the
  // coordinate the reactor produces, so demanding ${project.version} would
  // fail resolution.  A pin at any *other* version is drift, and is reported
  // below against the plugin's version instead of the repo version.
  const lockedPluginVersions = readLockedPluginVersions(facts);

  for (const f of facts) {
    if (
      f.version !== null &&
      f.version !== expectedVersion &&
      !lockedPluginRelPaths.has(f.relPath)
    ) {
      problems.push({
        relPath: f.relPath,
        message: `${f.version} (expected ${expectedVersion})`,
      });
    }
    if (
      f.parent &&
      f.parent.version &&
      f.parent.artifactId &&
      inRepoArtifacts.has(f.parent.artifactId) &&
      f.parent.version !== expectedVersion
    ) {
      problems.push({
        relPath: f.relPath,
        message: `parent ${f.parent.artifactId} is ${f.parent.version} (expected ${expectedVersion})`,
      });
    }
    const stalePins = (f.dependencyVersions || [])
      .filter((d) => {
        if (!inRepoArtifacts.has(d.artifactId)) return false;
        // A pin on a locked plugin artifact must match that plugin's own
        // version, not the repo version.
        if (lockedPluginVersions.has(d.artifactId)) {
          return d.version !== lockedPluginVersions.get(d.artifactId);
        }
        return d.version !== expectedVersion;
      })
      .map((d) => ({
        artifactId: d.artifactId,
        version: d.version,
        expected: lockedPluginVersions.has(d.artifactId)
          ? lockedPluginVersions.get(d.artifactId)
          : expectedVersion,
      }));
    if (stalePins.length > 0) {
      const details = [
        ...new Set(stalePins.map((d) => `${d.artifactId}:${d.version} (expected ${d.expected})`)),
      ];
      problems.push({
        relPath: f.relPath,
        message: `in-repo dependency pinned to ${details.join(", ")}`,
      });
    }
    // 4. a <properties> entry pinning the PDK BOM version.  It is invisible to
    //    every <version> check above, and a stale value fails the Docker build
    //    late — after the artifact jobs — with "Non-resolvable import POM".
    if (
      f.pdkBomVersion &&
      !f.pdkBomVersion.includes("${") &&
      f.pdkBomVersion !== expectedVersion
    ) {
      problems.push({
        relPath: f.relPath,
        message: `property browser4.pdk.bom.version is ${f.pdkBomVersion} (expected ${expectedVersion})`,
      });
    }
  }

  // 5. A final (release) tree must not keep a locked plugin on a SNAPSHOT
  //    version.  The v4.17.6 release rewrite finalized every pom but restored
  //    the SNAPSHOT plugin versions, leaving 4.17.6-SNAPSHOT plugin jars in a
  //    4.17.6 reactor; the Maven build then failed to resolve them.  Snapshot
  //    plugin versions are fine while VERSION itself is a snapshot — never in
  //    a release tree.
  if (!expectedVersion.endsWith("-SNAPSHOT")) {
    for (const f of facts) {
      if (
        lockedPluginRelPaths.has(f.relPath) &&
        f.version &&
        f.version.endsWith("-SNAPSHOT")
      ) {
        problems.push({
          relPath: f.relPath,
          message: `SNAPSHOT plugin version ${f.version} in a ${expectedVersion} release tree`,
        });
      }
    }
  }

  return { facts, problems };
}

/** Check that all pom.xml files match the expected version. */
function checkAllPomVersions(expectedVersion) {
  if (findFiles(REPO_ROOT, "pom.xml", 8).length === 0) {
    checkItem("pom.xml", "error", "No pom.xml files found");
    process.exitCode = 1;
    return;
  }

  const { facts, problems } = checkPomVersions(expectedVersion);
  const problemsByPath = new Map();
  for (const p of problems) {
    problemsByPath.set(p.relPath, [...(problemsByPath.get(p.relPath) || []), p.message]);
  }

  for (const f of facts) {
    const messages = problemsByPath.get(f.relPath);
    if (messages) {
      checkItem(f.relPath, "failed", messages.join("; "));
      process.exitCode = 1;
    } else if (f.version !== null) {
      // A plugin owns its version, so report the pin instead of implying it
      // should match the repo version.
      checkItem(
        f.relPath,
        "passed",
        isLockedPluginRelPath(f.relPath) ? `locked ${f.version}` : f.version
      );
    } else {
      // Inherits its version from an in-repo parent — verified above.
      checkItem(f.relPath, "passed", `inherits ${f.parent?.version ?? "version"}`);
    }
  }
}

// ---------------------------------------------------------------------------
// Subcommand: release
// ---------------------------------------------------------------------------

function cmdRelease() {
  const versionFileContent = readBackendVersion();
  // A release version has neither a -SNAPSHOT nor an -rc.N suffix.
  const version = stripRc(stripSnapshot(versionFileContent));

  if (versionFileContent !== version) {
    console.log(`Converting to release: ${versionFileContent} -> ${version}`);

    // Write release version to VERSION file
    writeFileSync(join(REPO_ROOT, "VERSION"), version + "\n");
    console.log(`  Updated VERSION: ${versionFileContent} -> ${version}`);
  } else {
    console.log(`VERSION file already contains release version: ${version}`);
    console.log("Proceeding with file updates to ensure consistency (idempotent)...");
  }

  // Replace in pom.xml, README.md, README.zh.md, llm-config.md
  const lockedPluginState = captureLockedPluginState();
  const filePatterns = ["pom.xml", "llm-config.md", "README.md", "README.zh.md"];
  for (const pattern of filePatterns) {
    const files = findFiles(REPO_ROOT, pattern, 8);
    for (const file of files) {
      let content = readFileSync(file, "utf-8");
      if (versionFileContent !== version && content.includes(versionFileContent)) {
        content = content.replaceAll(versionFileContent, version);
        writeFileSync(file, content);
        console.log(`  Updated ${relative(REPO_ROOT, file)}: ${versionFileContent} -> ${version}`);
      }
    }
  }

  // The blanket replacement above also stripped the -SNAPSHOT from locked
  // plugin poms and from every pin on them.  A plugin that already carries a
  // final version keeps it (its code did not change); a plugin still sitting on
  // the repo's SNAPSHOT is finalized with the rest of the reactor — a release
  // cannot ship SNAPSHOT-named artifacts or mix them with final ones.
  const releaseState = releaseLockedPluginState(lockedPluginState);
  const snapshotState = snapshotLockedPluginState(lockedPluginState);
  if (snapshotState.ownVersions.length > 0 || snapshotState.pins.length > 0) {
    console.log(
      `  Finalizing ${snapshotState.ownVersions.length} SNAPSHOT plugin version(s) ` +
        `and ${snapshotState.pins.length} pin(s) with the release ` +
        `(only already-final plugin versions stay locked).`
    );
    for (const line of finalizeSnapshotLockedVersions(snapshotState, version)) {
      console.log(`    ${line}`);
    }
  }
  restoreLockedPluginVersions(releaseState);
  assertNoSnapshotReactorVersions(version);

  // Sync CLI files (Cargo.toml, package.json) to the release version
  console.log("Syncing CLI files to release version...");
  cmdCliSync([]);

  console.log(`\nRelease version conversion complete: ${version}`);
}

// ---------------------------------------------------------------------------
// Subcommand: bump
// ---------------------------------------------------------------------------

/**
 * Prompt for confirmation on the terminal.
 *
 * In non-TTY environments (CI pipelines, redirected stdin) we auto-confirm.
 * This is intentional — CI workflows use --dry-run first to review, then call
 * the non-interactive path.  Combined with validateVersion(), command injection
 * via a malicious VERSION file is mitigated before reaching this point.
 */
async function confirm(prompt) {
  if (!process.stdin.isTTY) return true;
  const rl = createInterface({ input: process.stdin, output: process.stdout });
  return new Promise((resolve) => {
    rl.question(prompt, (answer) => {
      rl.close();
      const a = answer.trim();
      resolve(a === "" || a === "Y" || a === "y");
    });
  });
}

async function cmdBump(args) {
  const partIdx = args.findIndex(
    (a) =>
      a === "major" ||
      a === "minor" ||
      a === "patch" ||
      a === "rc" ||
      a === "prerelease"
  );
  if (partIdx === -1) {
    console.error("ERROR: Must specify part to bump: major, minor, patch, or rc");
    console.error("Usage: node bin/version.mjs bump <major|minor|patch|rc> [--dry-run] [--skip-precheck]");
    process.exit(1);
  }
  // "prerelease" is an alias for the rc candidate flow.
  const part = args[partIdx] === "prerelease" ? "rc" : args[partIdx];
  const isRcBump = part === "rc";
  const dryRun = args.includes("--dry-run");
  const skipPrecheck = args.includes("--skip-precheck");

  // Ensure we're not on main/master
  let currentBranch;
  try {
    currentBranch = execSync("git rev-parse --abbrev-ref HEAD", {
      stdio: ["ignore", "pipe", "ignore"],
    }).toString().trim();
  } catch {
    console.error("ERROR: Cannot determine current git branch.");
    process.exit(1);
  }
  if (currentBranch === "master" || currentBranch === "main") {
    console.error(`You are on the '${currentBranch}' branch. Please switch to a feature branch first.`);
    process.exit(1);
  }

  // Read current version
  const snapshotVersion = readBackendVersion();
  const version = stripSnapshot(snapshotVersion);
  const parsed = parseSemver(version);
  if (!parsed) {
    console.error(`ERROR: Version '${version}' does not match X.Y.Z (or X.Y.Z-rc.N) format.`);
    process.exit(1);
  }

  // An rc bump produces (or increments) the -rc.N prerelease itself, which
  // replaces -SNAPSHOT as the version's prerelease marker — so no extra
  // -SNAPSHOT suffix is appended in that case.
  const nextVersion = isRcBump ? bumpRc(version) : bumpSemverPart(version, part);
  const nextSnapshot = isRcBump ? nextVersion : `${nextVersion}-SNAPSHOT`;

  // Precheck: verify current version is published (unless skipped). rc bumps
  // skip it by design — an rc candidate precedes release, so the current
  // version is not expected to be published yet.
  if (!skipPrecheck && !dryRun && !isRcBump) {
    console.log("");
    console.log(`Running publish-status precheck for version v${version}...`);
    console.log("---------------------------------------------------------");
    const checkScript = join(REPO_ROOT, "bin", "release", "check-publish-status.ps1");
    if (existsSync(checkScript)) {
      const pwsh = process.platform === "win32" ? "pwsh.exe" : "pwsh";
      try {
        execSync(`${pwsh} -NoProfile -File "${checkScript}" -Version ${version}`, {
          cwd: REPO_ROOT,
          stdio: "inherit",
        });
      } catch {
        console.error("");
        console.error(
          `Precheck failed: version v${version} has not been fully published. ` +
          "Ensure the version is the latest GitHub release and pulsar-bom is on Maven Central. " +
          "Use --skip-precheck to bypass this check."
        );
        process.exit(1);
      }
    } else {
      console.warn(`check-publish-status.ps1 not found at '${checkScript}'. Skipping precheck.`);
    }
    console.log("---------------------------------------------------------");
    console.log("");
  } else if (isRcBump && !dryRun) {
    console.log("");
    console.log("Precheck skipped (rc bump): rc candidates precede release, so the current version is not expected to be published yet.");
    console.log("");
  } else if (skipPrecheck && !dryRun) {
    console.log("");
    console.log("Precheck skipped (--skip-precheck). Proceeding without publish-status verification.");
    console.log("");
  }

  console.log(`Current version: ${snapshotVersion}`);
  console.log(`New version:     ${nextSnapshot}`);

  // Try-run mode: show what would happen and exit
  if (dryRun) {
    console.log("");
    console.log("========== DRY-RUN MODE ==========");
    console.log("No changes will be made.");
    console.log("");
    console.log("The following actions would be performed:");
    console.log(`  1. Update VERSION file: '${snapshotVersion}' -> '${nextSnapshot}'`);
    console.log(`  2. Run Maven versions:set -DnewVersion=${nextSnapshot} on all modules`);
    console.log("     (locked plugin versions under browser4-plugins/ and the pins on them stay unchanged)");
    console.log(`  3. Update root pom.xml <tag>: 'v${version}' -> 'v${nextVersion}'`);
    console.log(`  4. Update <browser4.pdk.bom.version> in browser4-pdk/pom.xml; '${snapshotVersion}' -> '${nextSnapshot}'`);
    console.log("  5. Sync the CLI track (cli/package.json, cli/browser4-cli/Cargo.toml, Cargo.lock)");
    if (isRcBump) {
      console.log("  6. Winget manifest: skipped (prereleases ship no installer)");
    } else {
      console.log(`  6. Materialize the v${nextVersion} winget manifest from the previous release`);
    }
    console.log("  7. git add .");
    console.log(`  8. git commit -m 'Bump version to v${nextVersion}'`);
    console.log("  9. git push");
    console.log("");
    console.log("Files that would be modified:");
    console.log("  - VERSION");
    console.log("  - pom.xml (root: <tag> update)");
    console.log("  - pom.xml (all modules: <version> update via Maven)");
    console.log("  - browser4-pdk/pom.xml (<browser4.pdk.bom.version> property)");
    console.log("  - cli/package.json, cli/browser4-cli/Cargo.toml, cli/browser4-cli/Cargo.lock");
    if (!isRcBump) {
      console.log(`  - cli/browser4-launcher/installer/winget/Browser4/${nextVersion}/ (four manifest files)`);
    }
    console.log("==================================");
    process.exit(0);
  }

  // Update VERSION file
  writeFileSync(join(REPO_ROOT, "VERSION"), nextSnapshot + "\n");

  // versions:set also rewrites the plugin poms and every pin on a plugin
  // artifact; snapshot them so they can be put back unchanged.
  const lockedPluginState = captureLockedPluginState();

  // Run Maven versions:set
  const isWindows = process.platform === "win32";
  const mvnCmd = isWindows
    ? join(REPO_ROOT, "mvnw.cmd")
    : join(REPO_ROOT, "mvnw");
  const mvnArgs = [
    "versions:set",
    `-DnewVersion=${nextSnapshot}`,
    "-DprocessAllModules",
    "-DgenerateBackupPoms=false",
  ];
  try {
    if (isWindows) {
      execSync(`cmd /c "${mvnCmd}" ${mvnArgs.join(" ")}`, {
        cwd: REPO_ROOT,
        stdio: "inherit",
      });
    } else {
      execSync(`"${mvnCmd}" ${mvnArgs.join(" ")}`, {
        cwd: REPO_ROOT,
        stdio: "inherit",
      });
    }
  } catch {
    console.error("Maven versions:set command failed. Reverting VERSION file and any modified pom.xml files.");
    writeFileSync(join(REPO_ROOT, "VERSION"), snapshotVersion + "\n");
    // Revert all tracked pom.xml files that Maven may have partially modified.
    // We do this in JS to stay cross-platform (avoids Unix-only shell syntax).
    try {
      const changed = execSync('git diff --name-only -- "pom.xml" "*/pom.xml"', {
        cwd: REPO_ROOT, stdio: ["ignore", "pipe", "ignore"],
      }).toString().trim();
      if (changed) {
        const files = changed.split("\n").filter(Boolean);
        for (const f of files) {
          execSync(`git checkout -- "${f}"`, { cwd: REPO_ROOT, stdio: "pipe" });
        }
      }
    } catch { /* best-effort revert */ }
    process.exit(1);
  }

  // Put the locked plugin versions (and the pins on them) back: an unchanged
  // plugin must not get a new version on every repo bump.
  restoreLockedPluginVersions(lockedPluginState);

  // Update root pom.xml <tag> (read actual value first so a drifted tag
  // cannot silently fail to update).
  setPomTag(`v${nextVersion}`);

  // mvn versions:set leaves <properties> alone — sync the PDK BOM pin here or
  // the Docker build imports a BOM that was never published.
  setPdkBomVersionProperty(nextSnapshot);

  // The CLI track derives its version from VERSION minus -SNAPSHOT, and
  // versions:set cannot touch it. Without this step the post-release bump
  // leaves cli/package.json and cli/browser4-cli/Cargo.toml on the version that
  // was just released, so `node bin/version.mjs check` (and the CI lint built on
  // it) fails right after every bump — which is exactly what happened to
  // v4.17.4 → v4.17.5 and needed a hand-written follow-up commit.
  console.log("");
  console.log("Syncing the CLI version track...");
  cmdCliSync([]);

  // Materialize the next release's winget manifest.  trigger-release refuses
  // to tag without it and release.yml's "Stamp winget installer hash" step
  // fails ~30 minutes into the run, so leaving it to a hand-written commit
  // aborted or re-ran every one of v4.17.1-v4.17.5.  Prereleases are skipped
  // (no installer job), and a failure only warns: the release gate is still
  // the backstop.
  if (!isRcBump) {
    console.log("");
    console.log(`Materializing the winget manifest for v${nextVersion}...`);
    const wingetScript = join(REPO_ROOT, "bin", "release", "new-winget-manifest.ps1");
    const pwshExe = isWindows ? "pwsh.exe" : "pwsh";
    if (existsSync(wingetScript)) {
      try {
        execSync(`${pwshExe} -NoProfile -File "${wingetScript}" -Version ${nextVersion}`, {
          cwd: REPO_ROOT,
          stdio: "inherit",
        });
      } catch {
        console.warn(
          `WARNING: could not materialize the v${nextVersion} winget manifest. ` +
          "trigger-release.ps1 will refuse to tag until it exists."
        );
      }
    } else {
      console.warn(`new-winget-manifest.ps1 not found at '${wingetScript}'. Skipping the winget manifest.`);
    }
  }

  // Confirm and commit
  const comment = `Bump version to v${nextVersion}`;
  console.log(`Ready to commit with comment: <${comment}>`);
  const ok = await confirm("Are you sure to continue? [Y/n] ");
  if (!ok) {
    console.log("Operation cancelled. Run 'git checkout .' to revert changes.");
    process.exit(0);
  }

  try {
    execSync("git add .", { cwd: REPO_ROOT, stdio: "inherit" });
    execSync(`git commit -m "${comment}"`, { cwd: REPO_ROOT, stdio: "inherit" });
    execSync("git push", { cwd: REPO_ROOT, stdio: "inherit" });
    console.log(`Version bumped to ${nextVersion} and changes pushed to remote.`);
  } catch (e) {
    console.error("Git operation failed:", e.message);
    process.exit(1);
  }
}

// ---------------------------------------------------------------------------
// Helpers: release info & change summary (used by auto)
// ---------------------------------------------------------------------------

/** Get the latest GitHub release tag, falling back to git tags. */
function getLatestReleaseTag() {
  try {
    // Try gh CLI first (gives us actual GitHub Releases). Exclude
    // prereleases (e.g. -rc.N) so "last release" means the last stable one —
    // rc candidates are prereleases of the *upcoming* patch, not releases.
    // Parse JSON in Node rather than using --jq, so the command works on
    // Windows (cmd.exe doesn't handle single quotes in --jq '…').
    const raw = execSync("gh release list --limit 1 --exclude-pre-releases --json tagName", {
      cwd: REPO_ROOT, stdio: ["ignore", "pipe", "ignore"],
      timeout: 10_000,
    }).toString().trim();
    if (raw) {
      const parsed = JSON.parse(raw);
      if (parsed.length > 0 && parsed[0].tagName) {
        return parsed[0].tagName;
      }
    }
  } catch { /* fall through */ }

  // Fallback: latest stable semver tag (exclude -rc.N, -ci.N, etc.)
  // Filter in JS rather than using grep/head, so the pipeline also works on
  // Windows where execSync defaults to cmd.exe (which lacks those commands).
  try {
    const raw = execSync("git tag --sort=-v:refname", {
      cwd: REPO_ROOT, stdio: ["ignore", "pipe", "ignore"],
    }).toString().trim();
    const stableTag = raw
      .split("\n")
      .map((t) => t.trim())
      .filter(Boolean)
      .find((t) => /^v?\d+\.\d+\.\d+$/.test(t));
    if (stableTag) return stableTag;
  } catch { /* fall through */ }

  // Last resort: git describe
  try {
    const desc = execSync("git describe --tags --abbrev=0", {
      cwd: REPO_ROOT, stdio: ["ignore", "pipe", "ignore"],
    }).toString().trim();
    if (desc) return desc;
  } catch { /* ignore */ }
  return null;
}

/**
 * Print a section of git log / diff stat lines, indented and capped.
 * @param {string} title
 * @param {string} lines  — raw multi-line output from git
 * @param {number} max    — max lines to show
 */
function printGitSummary(title, lines, max) {
  const entries = lines.trim().split("\n").filter(Boolean);
  if (!entries.length) {
    console.log(`  ${title}: (none)`);
    return;
  }
  console.log(`  ${title} (${entries.length}):`);
  for (const line of entries.slice(0, max)) {
    // Strip leading whitespace from diff-stat lines
    console.log(`    ${line.trim()}`);
  }
  if (entries.length > max) {
    console.log(`    ... and ${entries.length - max} more`);
  }
}

/** Get the upstream base branch (origin/main or origin/master). */
function getBaseBranch() {
  for (const name of ["origin/main", "origin/master"]) {
    try {
      execSync(`git rev-parse --verify ${name}`, { cwd: REPO_ROOT, stdio: "ignore" });
      return name;
    } catch { /* try next */ }
  }
  // Fall back to local
  for (const name of ["main", "master"]) {
    try {
      execSync(`git rev-parse --verify ${name}`, { cwd: REPO_ROOT, stdio: "ignore" });
      return name;
    } catch { /* try next */ }
  }
  return null;
}

// ---------------------------------------------------------------------------
// Subcommand: auto (bump backend patch + conditionally bump CLI patch)
// ---------------------------------------------------------------------------

async function cmdAuto(args) {
  // Default is dry-run.  --commit applies the bump, commits, and pushes.
  const commit = args.includes("--commit");
  // --dry-run is kept as an explicit no-op alias for the default.
  const dryRun = args.includes("--dry-run");

  // ---- Verify we're not on main/master ----
  let currentBranch;
  try {
    currentBranch = execSync("git rev-parse --abbrev-ref HEAD", {
      stdio: ["ignore", "pipe", "ignore"],
    }).toString().trim();
  } catch {
    console.error("ERROR: Cannot determine current git branch.");
    process.exit(1);
  }
  if (currentBranch === "master" || currentBranch === "main") {
    console.error(
      `You are on the '${currentBranch}' branch. Auto-bump is disabled on protected branches.`
    );
    process.exit(1);
  }

  // ================================================================
  // PHASE 1 — Gather information
  // ================================================================

  // Local version (unified — CLI and backend share the same version)
  const snapshotVersion = readBackendVersion();
  const localVersion = stripSnapshot(snapshotVersion);
  if (!parseSemver(localVersion)) {
    console.error(`ERROR: Version '${localVersion}' does not match X.Y.Z format.`);
    process.exit(1);
  }

  // CLI version is the same, just without -SNAPSHOT
  const localCli = localVersion;

  // Release info (query BEFORE computing next versions)
  const lastReleaseTag = getLatestReleaseTag();
  const publishedNpm = getLatestNpmVersion("browser4-cli");

  // Parse last-release version (strip leading "v" and any prerelease suffix
  // like "-ci.1" from the git tag, e.g. "v4.11.11-ci.1" → "4.11.11")
  const lastReleaseBackend = lastReleaseTag
    ? lastReleaseTag.replace(/^v/, "").replace(/-.*$/, "")
    : localVersion;

  // ---- Compute next version from last RELEASE (not local) ----
  const nextBackend = bumpSemverPart(lastReleaseBackend, "patch");
  const nextSnapshot = `${nextBackend}-SNAPSHOT`;
  const backendChanged = nextBackend !== localVersion;

  // Guard against accidental downgrades when local version is already ahead
  // of the computed next-patch-from-release (e.g. after a manual minor bump).
  if (backendChanged) {
    const localParsed = parseSemver(localVersion);
    const nextParsed = parseSemver(nextBackend);
    if (localParsed && nextParsed) {
      const localIsAhead =
        localParsed.major > nextParsed.major ||
        (localParsed.major === nextParsed.major && localParsed.minor > nextParsed.minor) ||
        (localParsed.major === nextParsed.major && localParsed.minor === nextParsed.minor && localParsed.patch > nextParsed.patch);
      if (localIsAhead) {
        console.error(
          `ERROR: Auto-bump would downgrade from ${snapshotVersion} to ${nextSnapshot}. ` +
          `The local version is already ahead of the next patch after ${lastReleaseTag || "last release"}. ` +
          "Use 'node bin/version.mjs bump <major|minor|patch>' to bump manually."
        );
        process.exit(1);
      }
    }
  }

  // Changes summary (commits + files since last tag, or vs base branch)
  const sinceRef = lastReleaseTag || getBaseBranch() || "HEAD~10";
  let commitLog = "", fileStat = "";
  try {
    commitLog = execSync(`git log --oneline ${sinceRef}..HEAD`, {
      cwd: REPO_ROOT, stdio: ["ignore", "pipe", "ignore"],
    }).toString().trim();
  } catch { /* ignore */ }
  try {
    fileStat = execSync(`git diff --stat ${sinceRef}..HEAD`, {
      cwd: REPO_ROOT, stdio: ["ignore", "pipe", "ignore"],
    }).toString().trim();
  } catch { /* ignore */ }

  // ================================================================
  // PHASE 2 — Display
  // ================================================================

  console.log("");
  console.log("══════════════════════════════════════════════");
  console.log("           AUTO-BUMP — Plan");
  console.log("══════════════════════════════════════════════");
  console.log("");

  // --- Last Release ---
  console.log("┌─ Last Release");
  if (lastReleaseTag) {
    console.log(`│  GitHub:  ${lastReleaseTag}  (version=${lastReleaseBackend})`);
  } else {
    console.log(`│  GitHub:  (no release found)`);
  }
  console.log(`│  npm:     ${publishedNpm ? `browser4-cli@${publishedNpm}` : "(not published yet)"}`);
  console.log(`│  Local:   ${snapshotVersion}  (CLI: ${localCli})`);
  console.log("");

  // --- Proposed Bump ---
  console.log("┌─ Proposed Version Bump (next patch after last release)");
  if (backendChanged) {
    console.log(`│  Unified: ${snapshotVersion}  →  ${nextSnapshot}`);
  } else {
    console.log(`│  Unified: ${snapshotVersion}  (already at next after ${lastReleaseTag || "last release"})`);
  }
  console.log("");

  // --- Changes Since Last Release ---
  console.log("┌─ Changes Since Last Release");
  if (sinceRef && (commitLog || fileStat)) {
    printGitSummary("Commits", commitLog, 15);
    if (fileStat) {
      console.log("");
      printGitSummary("Files", fileStat, 12);
    }
  } else {
    console.log("  (could not determine change set)");
  }
  console.log("");

  // ================================================================
  // PHASE 3 — Act
  // ================================================================

  if (!commit) {
    // Default (or explicit --dry-run): show plan only, no changes.
    console.log("══════════════════════════════════════════════");
    console.log("  DRY-RUN — No changes have been made.");
    if (!dryRun) {
      console.log("  Add --commit to apply the bump, commit, and push.");
    }
    console.log("══════════════════════════════════════════════");
    console.log("");
    return;
  }

  // If nothing to bump, exit cleanly
  if (!backendChanged) {
    console.log("Nothing to bump — version is already up to date.");
    return;
  }

  // Confirm
  const ok = await confirm("Proceed with auto-bump? [Y/n] ");
  if (!ok) {
    console.log("Auto-bump cancelled.");
    process.exit(0);
  }
  console.log("");

  // ---- Apply bump ----
  writeFileSync(join(REPO_ROOT, "VERSION"), nextSnapshot + "\n");

  // versions:set also rewrites the plugin poms and every pin on a plugin
  // artifact; snapshot them so they can be put back unchanged.
  const lockedPluginState = captureLockedPluginState();

  // Run Maven versions:set
  const isWindows = process.platform === "win32";
  const mvnCmd = isWindows ? join(REPO_ROOT, "mvnw.cmd") : join(REPO_ROOT, "mvnw");
  const mvnArgs = [
    "versions:set",
    `-DnewVersion=${nextSnapshot}`,
    "-DprocessAllModules",
    "-DgenerateBackupPoms=false",
  ];
  try {
    if (isWindows) {
      execSync(`cmd /c "${mvnCmd}" ${mvnArgs.join(" ")}`, {
        cwd: REPO_ROOT,
        stdio: "inherit",
      });
    } else {
      execSync(`"${mvnCmd}" ${mvnArgs.join(" ")}`, {
        cwd: REPO_ROOT,
        stdio: "inherit",
      });
    }
  } catch {
    console.error("Maven versions:set failed. Reverting VERSION file and any modified pom.xml files.");
    writeFileSync(join(REPO_ROOT, "VERSION"), snapshotVersion + "\n");
    // Revert all tracked pom.xml files that Maven may have partially modified.
    try {
      const changed = execSync('git diff --name-only -- "pom.xml" "*/pom.xml"', {
        cwd: REPO_ROOT, stdio: ["ignore", "pipe", "ignore"],
      }).toString().trim();
      if (changed) {
        const files = changed.split("\n").filter(Boolean);
        for (const f of files) {
          execSync(`git checkout -- "${f}"`, { cwd: REPO_ROOT, stdio: "pipe" });
        }
      }
    } catch { /* best-effort revert */ }
    process.exit(1);
  }

  // Put the locked plugin versions (and the pins on them) back.
  restoreLockedPluginVersions(lockedPluginState);

  // Update root pom.xml <tag> (read actual value first so a drifted tag
  // cannot silently fail to update).
  setPomTag(`v${nextBackend}`);

  // `mvn versions:set` leaves <properties> alone — sync the PDK BOM pin here as
  // well (cmdBump already does), or the bumped tree fails `version.mjs check`
  // and the Docker build imports a BOM that was never published.
  setPdkBomVersionProperty(nextSnapshot);

  // Sync CLI files (Cargo.toml, package.json) to the new unified version
  cmdCliSync([]);

  // ---- Summary ----
  console.log(`\nAuto-bump complete: ${snapshotVersion} -> ${nextSnapshot}`);

  // ---- Commit & push ----
  const msg = `Auto-bump version to ${nextSnapshot}`;
  try {
    execSync("git add .", { cwd: REPO_ROOT, stdio: "inherit" });
    execSync(`git commit -m "${msg}"`, { cwd: REPO_ROOT, stdio: "inherit" });
    execSync("git push", { cwd: REPO_ROOT, stdio: "inherit" });
    console.log("Changes committed and pushed to remote.");
  } catch (e) {
    console.error("Git operation failed:", e.message);
    process.exit(1);
  }
}

// ---------------------------------------------------------------------------
// Subcommand: check
// ---------------------------------------------------------------------------

/**
 * Scan every in-repo `META-INF/browser4-plugin.json` (excluding build output,
 * hidden dirs, node_modules, and archetype template resources) and return its
 * declared sdkVersion. Declarations starting with `${` are build-injected
 * placeholders (browser4-pdk resources filtering) and are exempt from the
 * literal-equality check.
 */
function scanPluginManifestSdkVersions() {
  const results = [];
  const excludedSegments = new Set(["target", "node_modules", "archetype-resources"]);
  function walk(dir) {
    let entries;
    try {
      entries = readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      const name = entry.name;
      if (name.startsWith(".")) continue;
      if (entry.isDirectory()) {
        if (!excludedSegments.has(name)) walk(join(dir, name));
      } else if (name === "browser4-plugin.json" && dir.endsWith("META-INF")) {
        const full = join(dir, name);
        const content = readFileSync(full, "utf-8");
        const m = content.match(/"sdkVersion"\s*:\s*"([^"]*)"/);
        results.push({ path: full, sdkVersion: m ? m[1] : null });
      }
    }
  }
  walk(REPO_ROOT);
  return results;
}

function cmdCheck() {
  console.log("Version Consistency Check");
  console.log("==========================");
  console.log("");

  let allPassed = true;

  // 1. VERSION file
  const versionPath = join(REPO_ROOT, "VERSION");
  let versionFileVersion = "";
  if (existsSync(versionPath)) {
    versionFileVersion = readFileSync(versionPath, "utf-8").trim();
    checkItem("VERSION", "passed", versionFileVersion);
  } else {
    checkItem("VERSION", "error", "VERSION file not found");
    allPassed = false;
  }

  // 2. Root pom.xml <version> (project version, not parent)
  const pomPath = join(REPO_ROOT, "pom.xml");
  let pomVersion = "";
  if (existsSync(pomPath)) {
    pomVersion = readPomProjectVersion(pomPath);
    if (pomVersion === null) {
      checkItem("pom.xml", "error", "Cannot parse <version>");
      allPassed = false;
    } else if (pomVersion === versionFileVersion) {
      checkItem("pom.xml", "passed", pomVersion);
    } else {
      checkItem("pom.xml", "failed", `${pomVersion} (expected ${versionFileVersion})`);
      allPassed = false;
    }
  } else {
    checkItem("pom.xml", "error", "File not found");
    allPassed = false;
  }

  // 3. SNAPSHOT consistency
  const versionIsSnapshot = versionFileVersion.endsWith("-SNAPSHOT");
  const pomIsSnapshot = pomVersion.endsWith("-SNAPSHOT");
  if (pomVersion && versionIsSnapshot !== pomIsSnapshot) {
    checkItem("SNAPSHOT consistency", "failed", "VERSION and pom.xml disagree on SNAPSHOT status");
    allPassed = false;
  } else {
    checkItem("SNAPSHOT consistency", "passed", versionIsSnapshot ? "SNAPSHOT" : "RELEASE");
  }

  // 3b. Module poms: own <version> and in-repo <parent><version> must match
  //     VERSION. A module pom normally inherits its version, so a stale parent
  //     reference is invisible to the root-pom check above — yet it builds the
  //     module under the old version and breaks any sibling that depends on
  //     ${project.version}.
  const { facts: pomFacts, problems: pomProblems } = checkPomVersions(versionFileVersion);
  if (pomProblems.length === 0) {
    // Plugin poms under browser4-plugins/ own their version; report how many
    // are pinned so a green check is not mistaken for "everything follows
    // VERSION".
    const lockedPlugins = readLockedPluginVersions(pomFacts).size;
    const detail = lockedPlugins > 0
      ? `${pomFacts.length} pom.xml scanned, ${lockedPlugins} locked plugin version(s)`
      : `${pomFacts.length} pom.xml scanned`;
    checkItem("module pom versions", "passed", detail);
  } else {
    for (const p of pomProblems) {
      checkItem(p.relPath, "failed", p.message);
    }
    allPassed = false;
  }

  // 4. CLI: Cargo.toml and package.json must match VERSION (minus -SNAPSHOT)
  const expectedCliVersion = stripSnapshot(versionFileVersion);
  const cargoPath = join(REPO_ROOT, "cli", "browser4-cli", "Cargo.toml");
  if (existsSync(cargoPath)) {
    const cargoContent = readFileSync(cargoPath, "utf-8");
    const cargoMatch = cargoContent.match(/\[package\][\s\S]*?version\s*=\s*"([^"]+)"/);
    if (cargoMatch) {
      const cargoVersion = cargoMatch[1];
      if (cargoVersion === expectedCliVersion) {
        checkItem("cli/Cargo.toml", "passed", `${cargoVersion} (matches VERSION)`);
      } else {
        checkItem("cli/Cargo.toml", "failed", `${cargoVersion} (expected ${expectedCliVersion})`);
        allPassed = false;
      }

      // Also check against package.json
      const packageJsonPath = join(REPO_ROOT, "cli", "package.json");
      if (existsSync(packageJsonPath)) {
        const pj = JSON.parse(readFileSync(packageJsonPath, "utf-8"));
        if (pj.version === expectedCliVersion) {
          checkItem("cli/package.json", "passed", `${pj.version} (matches VERSION)`);
        } else {
          checkItem("cli/package.json", "failed", `${pj.version} (expected ${expectedCliVersion})`);
          allPassed = false;
        }
      }
    } else {
      checkItem("cli/Cargo.toml", "error", "Cannot parse package.version");
      allPassed = false;
    }
  } else {
    checkItem("cli/Cargo.toml", "skipped", "File not found");
  }

  // 5. Plugin manifest sdkVersion: literal values must equal VERSION;
  //    ${...} placeholders are injected by the build (browser4-pdk filtering).
  const manifests = scanPluginManifestSdkVersions();
  if (manifests.length === 0) {
    checkItem("plugin manifests", "skipped", "no META-INF/browser4-plugin.json found");
  } else {
    const placeholders = manifests.filter((m) => m.sdkVersion?.startsWith("${")).length;
    let literalFailures = 0;
    for (const m of manifests) {
      const v = m.sdkVersion;
      if (v == null) {
        checkItem(`plugin ${m.path.slice(REPO_ROOT.length + 1)}`, "error", "missing sdkVersion");
        literalFailures++;
      } else if (!v.startsWith("${") && v !== versionFileVersion) {
        checkItem(
          `plugin ${m.path.slice(REPO_ROOT.length + 1)}`,
          "failed",
          `sdkVersion "${v}" (expected "${versionFileVersion}")`
        );
        literalFailures++;
      }
    }
    if (literalFailures === 0) {
      checkItem(
        "plugin manifests",
        "passed",
        `${manifests.length} scanned (${placeholders} build-injected, ${manifests.length - placeholders} literal)`
      );
    } else {
      allPassed = false;
    }
  }

  console.log("");
  if (allPassed) {
    console.log("✓ All version checks passed.");
  } else {
    console.log("✗ Some version checks failed.");
    process.exitCode = 1;
  }
}

// ---------------------------------------------------------------------------
// Subcommand: prerelease-check (used by trigger-release.ps1)
// ---------------------------------------------------------------------------

function cmdPrereleaseCheck() {
  const result = {
    consistent: true,
    isNextPatch: false,
    lastRelease: null,
    currentVersion: null,
    expectedNextPatch: null,
    issues: [],
  };

  // ── Phase 1: File-level version consistency ─────────────────────────
  const versionFileVersion = readBackendVersion();
  const cliVersion = stripSnapshot(versionFileVersion);
  result.currentVersion = cliVersion;

  // Check pom.xml version
  const pomPath = join(REPO_ROOT, "pom.xml");
  if (existsSync(pomPath)) {
    const pomVersion = readPomProjectVersion(pomPath);
    if (pomVersion === null) {
      result.consistent = false;
      result.issues.push("pom.xml: cannot parse <version>");
    } else if (pomVersion !== versionFileVersion) {
      result.consistent = false;
      result.issues.push(`pom.xml: "${pomVersion}" (expected "${versionFileVersion}")`);
    }
  } else {
    result.consistent = false;
    result.issues.push("pom.xml: file not found");
  }

  // Check Cargo.toml
  const cargoPath = join(REPO_ROOT, "cli", "browser4-cli", "Cargo.toml");
  if (existsSync(cargoPath)) {
    const cargoContent = readFileSync(cargoPath, "utf-8");
    const cargoMatch = cargoContent.match(/\[package\][\s\S]*?version\s*=\s*"([^"]+)"/);
    if (cargoMatch) {
      const cargoVersion = cargoMatch[1];
      if (cargoVersion !== cliVersion) {
        result.consistent = false;
        result.issues.push(`Cargo.toml: "${cargoVersion}" (expected "${cliVersion}")`);
      }
    } else {
      result.consistent = false;
      result.issues.push("Cargo.toml: cannot parse package.version");
    }
  }

  // Check package.json
  const packageJsonPath = join(REPO_ROOT, "cli", "package.json");
  if (existsSync(packageJsonPath)) {
    try {
      const pj = JSON.parse(readFileSync(packageJsonPath, "utf-8"));
      if (pj.version !== cliVersion) {
        result.consistent = false;
        result.issues.push(`package.json: "${pj.version}" (expected "${cliVersion}")`);
      }
    } catch {
      result.consistent = false;
      result.issues.push("package.json: cannot parse version");
    }
  }

  // Plugin manifest sdkVersion: literal values must equal VERSION;
  // ${...} placeholders are injected by the build (browser4-pdk filtering).
  for (const m of scanPluginManifestSdkVersions()) {
    const v = m.sdkVersion;
    if (v == null) {
      result.consistent = false;
      result.issues.push(`${m.path}: missing sdkVersion`);
    } else if (!v.startsWith("${") && v !== versionFileVersion) {
      result.consistent = false;
      result.issues.push(
        `${m.path}: sdkVersion "${v}" (expected "${versionFileVersion}")`
      );
    }
  }

  // ── Phase 2: Next-patch check against last release ──────────────────
  const lastReleaseTag = getLatestReleaseTag();
  result.lastRelease = lastReleaseTag;

  if (lastReleaseTag) {
    // Strip 'v' prefix and any prerelease suffix to get the base semver
    const lastBase = lastReleaseTag.replace(/^v/, "").replace(/-.*$/, "");
    const bumpResult = checkVersionBump(lastBase, cliVersion);

    // "already published" note means the version hasn't been bumped at all
    result.isNextPatch = bumpResult.ok && !bumpResult.note;

    if (!result.isNextPatch) {
      if (bumpResult.reason) {
        result.issues.push(bumpResult.reason);
      } else if (bumpResult.note) {
        result.issues.push(`Version ${cliVersion} is already published as ${lastReleaseTag}`);
      }

      // Compute expected next patch from last release
      const lastParsed = parseSemver(lastBase);
      if (lastParsed) {
        result.expectedNextPatch = `${lastParsed.major}.${lastParsed.minor}.${lastParsed.patch + 1}`;
      }
    }
  } else {
    // No previous release found — first release is always OK
    result.isNextPatch = true;
  }

  // ── Output ───────────────────────────────────────────────────────────
  console.log(JSON.stringify(result, null, 2));

  if (!result.consistent || !result.isNextPatch) {
    process.exit(1);
  }
}

// ---------------------------------------------------------------------------
// Subcommand: next (pure version computation — no writes, no git)
// Used by monitor-release.ps1 so the post-release bump rules live in one place.
//   node bin/version.mjs next            Next patch SNAPSHOT (X.Y.(Z+1)-SNAPSHOT)
//   node bin/version.mjs next rc         Next -rc.N candidate (rc.N+1)
//   node bin/version.mjs next release    Strip prerelease to the stable base (X.Y.Z)
// ---------------------------------------------------------------------------

function cmdNext(args) {
  const kind = args[0] || "patch";
  const version = readBackendVersion();
  let next = null;

  if (kind === "rc") {
    next = bumpRc(version);
  } else if (kind === "release") {
    next = stripRc(stripSnapshot(version));
  } else {
    // patch: advance the stable base (ignoring any prerelease) to X.Y.(Z+1)-SNAPSHOT
    const base = stripRc(stripSnapshot(version));
    const nextBase = bumpSemverPart(base, "patch");
    if (nextBase) next = `${nextBase}-SNAPSHOT`;
  }

  if (!next) {
    console.error(`ERROR: cannot compute next ${kind} version from '${version}'`);
    process.exit(1);
  }
  console.log(next);
}

// ---------------------------------------------------------------------------
// Main: parse subcommand
// ---------------------------------------------------------------------------

function printUsage() {
  console.log("Usage: node bin/version.mjs <command> [options]");
  console.log("");
  console.log("Browser4 uses a single unified version (VERSION file) across all modules.");
  console.log("");
  console.log("  Version queries");
  console.log("    show              Print project version");
  console.log("    show -v           Print version + git hash, branch, date");
  console.log("    next              Print next patch SNAPSHOT (pure computation)");
  console.log("    next rc           Print next -rc.N candidate (pure computation)");
  console.log("    next release      Print the stable base version (pure computation)");
  console.log("");
  console.log("  Version changes");
  console.log("    release           Strip -SNAPSHOT / -rc.N to finalize a release");
  console.log("    bump <part>       Bump major/minor/patch, update pom.xml, commit");
  console.log("    bump rc           Create or increment an -rc.N candidate (rc.1, rc.2, ...)");
  console.log("    bump <part> --dry-run    Show what would change without applying");
  console.log("    bump <part> --skip-precheck  Skip publish-status verification");
  console.log("    auto              Show bump plan (dry-run by default)");
  console.log("    auto --dry-run    Same as default (explicit dry-run)");
  console.log("    auto --commit     Apply bump, commit, and push");
  console.log("");
  console.log("  Full sync (VERSION → pom.xml, Cargo.toml, package.json, Cargo.lock, <tag>)");
  console.log("    sync              Sync VERSION to all dependent files");
  console.log("    sync --check      Check-only mode (exit 1 if out of sync)");
  console.log("    sync --dry-run    Show what would change without applying");
  console.log("");
  console.log("  CLI file sync (VERSION → package.json, Cargo.toml)");
  console.log("    cli show          Print CLI version (VERSION minus -SNAPSHOT)");
  console.log("    cli sync          Sync VERSION to CLI-dependent files");
  console.log("    cli sync --check  Check-only mode (exit 1 if out of sync)");
  console.log("    cli sync --dry-run  Show what would change without applying");
  console.log("");
  console.log("  Cross-cutting");
  console.log("    check             Check version consistency across all files");
  console.log("    prerelease-check  Check consistency + next-patch guard (JSON output)");
}

const args = process.argv.slice(2);

// Only show top-level help when no command given, or when -h/--help is the
// first argument (before any subcommand).
if (args.length === 0 || args[0] === "-h" || args[0] === "--help") {
  printUsage();
  process.exit(0);
}

const command = args[0];
const rest = args.slice(1);

switch (command) {
  case "show":
    cmdShow(rest);
    break;
  case "next":
    cmdNext(rest);
    break;
  case "cli":
    cmdCli(rest);
    break;
  case "release":
    cmdRelease();
    break;
  case "sync":
    cmdSync(rest);
    break;
  case "bump":
    await cmdBump(rest);
    break;
  case "auto":
    await cmdAuto(rest);
    break;
  case "check":
    cmdCheck();
    break;
  case "prerelease-check":
    cmdPrereleaseCheck();
    break;
  default:
    console.error(`Unknown command: ${command}`);
    console.error("");
    printUsage();
    process.exit(1);
}
