# Build-time analysis: runtime bundle and incremental reactor (4.17.x)

Measurements and fixes for the Java-side build cost on a 30+ module reactor.
Machine: Windows 11, PowerShell 7, Oracle GraalVM JDK 25.0.3, 20 logical cores.
(Kotlin-daemon handshake problems are GraalVM-specific.)

## Headline numbers

| Scenario | Before | After |
|---|---|---|
| Full runtime bundle build (`build-runtime-bundle.ps1`, no prior `target/`) | 979.7 s | 404 s Maven phase + ~330 s bundle phase |
| Warm incremental reactor (`install -Passet-bundle -DskipTests -T 1C`) | 83.2 s | 66.8 s (daemon) / 71.3 s (in-process) |
| Bundle assembly only (`-SkipMavenInstall`) | 77 s | unchanged |

The bundle phase itself (CLI Rust release rebuild ~5 min 18 s on a cold
`target/`, jdeps 34 s, jlink 10 s, zip 25 s) is unchanged; only the Maven phase
moved.

## Root causes

### 1. `pulsar-tests-common` compiled its main source set a third time

`browser4-tests/pulsar-tests-common/pom.xml` declared
`<sourceDirs>src/main/kotlin</sourceDirs>` at **plugin** level. Plugin-level
configuration is merged into *every* execution of the plugin — including the
`default-test-compile` / `default-test-kapt` executions that
`kotlin-maven-plugin`'s `extensions` mode generates — so the *test* compile
pointed at `src/main/kotlin`. Every build recompiled the whole main source set
(2119 lines) into `target/test-classes` and kept invalidating
`target/kotlin-ic/test`: 37 s per build instead of 0.4 s; module total 53.6 s →
14.7 s once the dirs were only declared inside the explicit executions.

Fix: `5a5957af42 perf(build): keep kotlin sourceDirs execution-scoped in pulsar-tests-common`.

### 2. `extensions` mode duplicated every Kotlin compile and ran kapt for nothing

The root POM had `kotlin-maven-plugin` with both `<extensions>true</extensions>`
and explicit `compile` / `test-compile` executions. Extensions mode adds
`default-compile` / `default-test-compile` / `default-kapt` /
`default-test-kapt` on top, i.e. every source set was compiled twice, and kapt
ran in all 30 modules although none declares an annotation processor
(`target/kaptStubs` was empty everywhere; ~5-7 s per module). The kapt mojo has
no `skip` parameter, so the only way to remove the cost is to drop extensions
mode.

Fix: `b1fe48458d perf(build): stop duplicate kotlin compiles and empty kapt runs`.
The effective POM now lists only `compile` (process-sources) and `test-compile`;
the only remaining `default-*` executions belong to `maven-compiler-plugin`
(Java). Modules that legitimately declare `extensions` themselves
(`browser4-pdk`, `browser4-standalone`) are untouched.

### 3. The Kotlin daemon was disabled preemptively on GraalVM

`build-runtime-bundle.ps1` added `-Dkotlin.compiler.daemon=false` whenever the
build JDK was GraalVM, because `UseJVMCICompiler` can break the daemon's RMI
handshake. The handshake failure is intermittent, not deterministic, and
in-process compilation costs 2-3 minutes on a clean build (404 s with the
daemon vs ~550 s without, measured on a clean reactor).

Fix: `fcef5e5dd3 perf(build): keep the Kotlin daemon for GraalVM bundle builds` —
try the daemon first, retry the install once with the daemon disabled when it
fails. This mirrors what `cli/browser4-cli/src/daemon.rs`
(`install_maven_modules`) already did for CLI-driven builds.

## Known remaining costs (not addressed)

- `maven-remote-resources-plugin` `bundle` goal: 2.5-3.3 s per module (~90 s per
  full build). It only injects the Apache license/NOTICE resources.
- Dev mode rebuilds the CLI binary in **release** profile whenever any Rust
  source is newer than the binary (5 min 18 s cold). A debug-profile dev binary
  would cut that, but the bundle must ship a release binary.
- `jdeps` (34 s) and `jlink` (10 s) run on every bundle assembly; both are
  cached only through the bundle `target/` directory.

## Reproduce

```powershell
# warm incremental reactor (daemon on)
.\mvnw.cmd -o -q install -Passet-bundle -DskipTests `
  "-Dmaven.jar.forceCreation=true" "-Dkotlin.compiler.incremental=true" -T 1C `
  -pl "!browser4-plugins/browser4-captcha,!browser4-plugins/browser4-document,!browser4-plugins/browser4-pptx,!browser4-plugins/browser4-profile-import,!browser4-plugins/browser4-summary-demo"

# clean reactor (what build-runtime-bundle.ps1 does before assembly)
.\mvnw.cmd clean -q -DskipTests
.\mvnw.cmd -o -q install -Passet-bundle -DskipTests "-Dmaven.jar.forceCreation=true" "-Dkotlin.compiler.incremental=true" -T 1C -pl "<same exclusions>"

# which Kotlin executions a module really has
.\mvnw.cmd -o -q help:effective-pom -pl browser4-tests/pulsar-tests-common "-Doutput=$env:TEMP\epc.xml"
Select-String -Path "$env:TEMP\epc.xml" -Pattern "<id>(default-)?(test-)?(compile|kapt)</id>"
```
