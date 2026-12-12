Title: Fix release.yml failure for tag v4.17.6
Description: The release.yml workflow run 48578590805 (tag v4.17.6) failed. Investigate the root cause, apply a fix, verify with tests, and commit.
Prompt: The workflow $WorkflowName (run 48578590805) for tag $Tag failed in CI.

## Context

- **Workflow:** release.yml
- **Tag:** v4.17.6
- **Run ID:** 48578590805
- **Run URL:** https://github.com/platonai/Browser4/actions/runs/48578590805


## Failed Jobs

- **Build macOS** (job ID: 149265967370)
- **Build core artifacts and Docker image** (job ID: 149265966550)

## Release Changelog

```text
Commits since v4.17.5:
1895a7211b docs(mcp): regenerate the tool reference from the registry 985f2a82a0 fix(coding): sync ModuleMap with the engine plugin test edges 8cbb66bc55 fix(pages): poll 202 screenshot responses and render placeholders as images 39aea14037 docs(skills): split discover and goal references within the line budget 64af7740f4 docs(skills): conform non-standard engine references to the M2/M4 lint 2f25753b0a docs(showcase): rewrite example prompts in plain language 73b8f4a525 fix(moli): close tabs and click inside frames on the CDP path 70b2e58a6f fix(crawl): keep the fetch session's engine for discovered pages 057864b3dc fix(moli): repair CDP Network event payloads in the compat patch 9b29421c4a fix(swarm): report the effective concurrency limits on create 01fc530357 fix(swarm): fail a batch when every extracted field is empty ccdfad6255 Merge remote-tracking branch 'origin/4.17.x' into 4.17.x 28f1eaebf3 feat(lightpanda): isolate non-standard browser compat and harden failure semantics 342ba04496 fix(release): keep plugin versions locked across repo bumps 4b2872862b test(ps1): re-record the token baseline and decide coverage for the new commands 30eb3d173b fix(swarm): rebind the crawl loop when its fetch session is closed or replaced 554fb4f621 feat(config): show read-only process configuration on the config page 7f9228c60c fix(attach): let the caller classify a browser-level CDP socket b795bf04c1 fix(agent-console): keep task titles after a language switch 3e65a56bb8 style(lightpanda): drop dead null checks on the non-null tab id ced63b5faf feat(lightpanda): drive lightpanda over its root CDP WebSocket 3fd46c5bab feat(config): show read-only backend configuration on the config page e85d023a26 fix(cli): make discover pick the right daily browser and surface reuse trade-offs c7b27f937d feat(web): add skills management page for registered skills and drafts 64309e3d57 feat(config): add runtime configuration page with skill settings 3768a58d8e feat(agent-console): refine session index/conversation and console UI 604a391cc5 chore(release): publish winget manifests and harden release/install scripts d1eac00b5c fix(cli): detect real extension presence and rebuild discover on browser facts (#669) 6ae5f550c3 docs(llm): make API-key setup explicit across config, READMEs, and the agent skill 90f9af7512 fix(swarm): stabilize task lifecycle, waiting and failure reporting da64289c17 docs: record the 4.17.x build-time analysis fcef5e5dd3 perf(build): keep the Kotlin daemon for GraalVM bundle builds b1fe48458d perf(build): stop duplicate kotlin compiles and empty kapt runs 5a5957af42 perf(build): keep kotlin sourceDirs execution-scoped in pulsar-tests-common 305d6a0735 docs(skill): drop the duplicated probe list from the DISCOVER step 882a7678bb feat(cli): warn when a non-paginated htmlsnapshot read floods the context 3e77377e90 perf(tips): persist the tip cursor so --show-tip actually rotates c349888d94 docs(cli): carry the concurrency, selector, and sandbox warnings into help c58b0dbe12 fix(cli): hint the stale-ref remedy on interaction failures; compress the CLI skill b79d436b5b Merge remote-tracking branch 'origin/main' into 4.17.x b94294f267 Bump version to v4.17.6 b1ebd85ead docs: highlight one agent driving all browsers
```

## Reproduce

`ash
# View all failed logs
gh run view 48578590805 --log-failed

# View the run in browser
gh run view 48578590805 --web
`

## Error Diagnostics

## Error Details

══ block 1 ══
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6652527Z  * [new branch]            fix/headless-stealth-consistency -> origin/fix/headless-stealth-consistency
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6652947Z  * [new branch]            fix/isolation-no-work-loss -> origin/fix/isolation-no-work-loss
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6653412Z  * [new branch]            fix/nightly-cli-e2e-failures -> origin/fix/nightly-cli-e2e-failures
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6653773Z  * [new branch]            fix/ps1-m6-crawl-cap    -> origin/fix/ps1-m6-crawl-cap
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6654154Z  * [new branch]            fix/showcase-asin-b0chwrxh8b -> origin/fix/showcase-asin-b0chwrxh8b
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6654976Z  * [new branch]            fix/smoke-paths-and-storage-state-test -> origin/fix/smoke-paths-and-storage-state-test

══ block 2 ══
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6666697Z  * [new branch]            worktree-experience-workflow -> origin/worktree-experience-workflow
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6667137Z  * [new branch]            worktree-fingerprint-loader-tests -> origin/worktree-fingerprint-loader-tests
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6667582Z  * [new branch]            worktree-fix-7-e2e-test-failures -> origin/worktree-fix-7-e2e-test-failures
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6668080Z  * [new branch]            worktree-fix-all-plugin-issues -> origin/worktree-fix-all-plugin-issues
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6668471Z  * [new branch]            worktree-fix-build-ps51 -> origin/worktree-fix-build-ps51
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6668869Z  * [new branch]            worktree-fix-chat-e2e-coverage -> origin/worktree-fix-chat-e2e-coverage

══ block 3 ══
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6671834Z  * [new branch]            worktree-fix-daily-maintenance-workflow -> origin/worktree-fix-daily-maintenance-workflow
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6672338Z  * [new branch]            worktree-fix-dsh-ps1-resolution -> origin/worktree-fix-dsh-ps1-resolution
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6672890Z  * [new branch]            worktree-fix-e2e-test-failures -> origin/worktree-fix-e2e-test-failures
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6673401Z  * [new branch]            worktree-fix-edit-file-in-editor -> origin/worktree-fix-edit-file-in-editor
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6673872Z  * [new branch]            worktree-fix-editor-startprocess -> origin/worktree-fix-editor-startprocess
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6674324Z  * [new branch]            worktree-fix-goto-enter-runs -> origin/worktree-fix-goto-enter-runs

══ block 4 ══
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6690745Z  * [new branch]            worktree-merge-3-prs-to-412 -> origin/worktree-merge-3-prs-to-412
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6691173Z  * [new branch]            worktree-merge-prs-ci-threshold -> origin/worktree-merge-prs-ci-threshold
Build core artifacts and Docker image	Checkout repository	2026-12-10T15:18:51.6691671Z  * [new branch]            worktree-monitor-workflow-failure-handler -> origin/worktree-monitor-workflow-failure-hand

... (truncated — run gh run view 48578590805 --log-failed for full logs)

## Instructions

1. **Categorize the failure:** Is it a test assertion change, a real regression, or an
   infrastructure/flake issue? Check the release changelog above to see what code changed.
2. **If tests need updating** (assertion format changed, output text changed):
   - Update the test assertions to match the new expected output
   - Check cli/browser4-cli/tests/e2e/scenarios/ for Rust E2E tests
   - Look at the recent commits for patterns in how test assertions are structured
3. **If it is a real regression:**
   - Identify the root cause from the error diagnostics
   - Trace the code path using the repository structure
   - Apply the minimal fix
4. **If it is a flaky test** (same test fails sporadically across runs):
   - Do NOT delete or skip the test
   - Add retry logic or fix the race condition
   - Check CLAUDE.md "Known CDP pitfalls" for common causes
5. **Verify:** Run the relevant test suite locally or examine the CI output for
   the specific test that failed. Make sure your change would resolve it.
6. **Commit:** Use a conventional-commit message, e.g.:
   `fix(test): update test assertions for changed CLI output`
