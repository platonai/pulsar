---
title: "Non-standard browser engines — required reading and engine index"
description: "Entry point for non-Chromium engines in Browser4: which engines exist, how each is selected, their verification status, and the mandatory per-engine reference to read before running any command."
tier: procedure
---

# Non-standard browser engines — required reading and engine index

**Standard** means a Chromium-based engine (Chrome, Edge, Brave, ego-lite,
cloakbrowser). Every other engine — **lightpanda**, **moli**, **obscura** — is
**non-standard**: it speaks CDP, but its CDP coverage, HTTP-status reporting and
accessibility-tree support are **engine-specific**.

> **Mandatory before using a non-standard engine:** read that engine's reference.
> Do not infer one engine's behaviour from another, and do not copy a workaround
> from one engine to another — their CDP coverage differs.

## Quick Start

```bash
# Managed launch: pick the engine as a backend channel
BROWSER4_SERVER_OPTS="-Dbrowser.channel=lightpanda" ...

# Attach to an engine server you started yourself
browser4-cli attach --cdp 'ws://127.0.0.1:9411/' --cdp-format browser --create-tab
```

Then open that engine's reference (table below) before issuing task commands.

## When to Use

Read this when a task targets a non-Chromium engine, or when you do not yet know
whether the selected browser follows Chromium semantics. Every assumption —
HTTP status, `snapshot`/refs, screenshots, downloads, `networkidle` — must be
checked on that engine before it is used in a task.

## How It Works

Selection is a **backend** decision: `browser.channel=<engine>` for a managed
launch, or `attach --cdp '<ws-url>' --cdp-format browser --create-tab` for an
already-running server. `open --channel <name>` only accepts the managed
Chromium channels; a non-standard engine is attach-only in the CLI.

All of them are **headless-first**. Do not assume window activation, visual
layout, or the full `Target`/`Page` domain until the engine's doc or a probe
confirms it.

### Engine index

| Engine | Channel / attach id | Reference | Verification status |
|---|---|---|---|
| **lightpanda** | `browser.channel=lightpanda`; attach `--cdp-format browser` | [browser-lightpanda.md](browser-lightpanda.md) | **E2E verified** in Browser4 (2026-12-10). Its limits are measured, not assumed. |
| **moli** | `browser.channel=moli` (`moli`, `moli-engine`, `lexmount`) | [browser-moli.md](browser-moli.md) | **Resolver integrated, not E2E verified** in Browser4. Capabilities must be probed. |
| **obscura** | `browser.channel=obscura` (`obscura-browser`, `obscura-headless`) | [browser-obscura.md](browser-obscura.md) | **Resolver integrated, not E2E verified** in Browser4. Capabilities must be probed. |

## Patterns

### How to probe a new engine before relying on it

```bash
# 1. Does it report a real HTTP status? A 404 must not read as 200.
browser4-cli goto "https://httpbin.org/status/404"
browser4-cli eval "() => document.title"

# 2. Does it expose an accessibility tree / refs?
browser4-cli snapshot --stdout

# 3. Does CSS extraction and interaction work?
browser4-cli htmlsnapshot get all text "body"
browser4-cli click "a[href]"
```

Record the answers in the engine's reference before writing a scenario that
depends on them. If a capability is missing, prefer CSS selectors + content
gates over emulating Chromium behaviour.

## Flags

| Flag / setting | Purpose |
|---|---|
| `browser.channel=<engine>` | Select the engine for a managed backend launch (`BROWSER4_SERVER_OPTS`). |
| `attach --cdp '<ws-url>'` | Attach to an engine server that is already running. |
| `--cdp-format browser` | The endpoint is the engine's browser-level socket, not a page socket. |
| `--create-tab` | Open the first target when the endpoint starts with zero pages. |
| `open --channel <name>` | Chromium channels only — non-standard engines are attach-only in the CLI. |

## Errors & Recovery

- **Chromium semantics assumed but missing** — the engine may not reproduce
  them: re-probe HTTP status, `snapshot`/refs, screenshots, downloads and
  `networkidle`, then fall back to CSS selectors with content assertions.
- **A workaround copied from another engine does not apply** — CDP coverage
  differs per engine; read that engine's own reference and probe before reuse.
- **A capability is confirmed missing** — prefer CSS selectors + content gates
  over emulating Chromium behaviour, and record the result in the engine's
  reference.