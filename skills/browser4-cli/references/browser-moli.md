---
title: "moli — capability notes (not E2E verified)"
description: "Required reading before using moli with Browser4. What the resolver configures, the measured single-page concurrency limit, and which capabilities (HTTP status, accessibility refs) are still unverified."
tier: procedure
---

# moli — capability notes (not E2E verified)

> **Verification status: resolver integrated, not E2E verified in Browser4.**
> The notes below come from the resolver (`MoliBinaryResolver`) and its recorded
> measurements, not from a full Browser4 E2E run. Do **not** copy lightpanda's
> limits to moli: HTTP-status reporting and accessibility-tree support are
> **unverified** here. Probe them before relying on them (see
> [non-standard-browsers.md](non-standard-browsers.md#how-to-probe-a-new-engine-before-relying-on-it)).

moli is a Rust headless browser (Lexmount) with a **non-Chromium engine**, aimed
at AI agents. It speaks CDP natively (also WebDriver Classic and BiDi), ships as
a single binary, and runs on Windows/macOS/Linux.

## Quick Start

- Managed backend channel: `browser.channel=moli` (aliases: `moli-engine`,
  `lexmount`). The resolver starts `moli serve --host … --port … --layout`.
- Binary lookup: `moli.path` first, then `PATH`, then common install locations.
- An already-running CDP server can be attached with
  `attach --cdp '<ws-url>' --cdp-format browser --create-tab`.

```bash
browser4-cli goto "https://example.com"
browser4-cli eval "() => document.title"
```

## When to Use

Use moli when a probe passes: it is an AI-agent-oriented headless engine, so it
fits selector-based extraction and single-page work. Keep crawl/swarm concurrency
at 1 until the upstream concurrency model is known, and do not rely on any
capability listed under Errors & Recovery until you have measured it.

## How It Works

`--layout` is always added: without it moli exposes DOM only, and
coordinates/screenshots do not work.

### Measured concurrency limit

The resolver records this measurement for **moli 1.1.28 on heavy pages**
(Amazon product pages):

- 6–12 concurrent tabs → every page returns an empty body (`got 200 0`) and the
  crawler enters a `Retry(1601)` storm;
- a single tab on the same page succeeds in 37–40 s;
- 2–5 concurrent tabs are **untested**.

Therefore `maxConcurrentPages = 1`. For crawl/swarm on moli, keep concurrency at
1 until the upstream concurrency model is known.

### Stealth

`stealthInjectable = true`: Browser4 injects its stealth script and UA rewrite.
This differs from Obscura, which has its own stealth layer.

## Patterns

### Safe starting loop

```bash
# Start with a smoke test, then add interaction only after the probe passes.
browser4-cli goto "https://example.com"
browser4-cli eval "() => document.title"
browser4-cli htmlsnapshot get all text "body"
browser4-cli snapshot --stdout        # does this engine expose refs?
```

Record the probe results in this document when they are measured.

## Flags

Resolver options (`moli.*`):

| Key | Default | Effect |
|---|---|---|
| `moli.path` | — | Explicit binary path (takes precedence over `PATH`). |
| `moli.resource` | `false` | Load images/fonts/media (off saves bandwidth). |
| `moli.block-private-networks` | `true` | Block private IPs; the resolver adds the flag unless disabled. |
| `moli.http-proxy` | — | Proxy passed to `--http-proxy`. |
| `moli.user-agent` | — | User-Agent override. |

## Errors & Recovery

Unverified — probe before use:

- HTTP status: moli may or may not emit `Network.*` events; do not assume `200`
  is accurate, and do not assume it is wrong either. Probe a 404 and a bad host.
- Accessibility tree: `snapshot` / refs may work; run `snapshot --stdout` first.
  Until verified, use CSS selectors and content assertions.
- Screenshots, downloads, dialogs, `networkidle` and visual coordinates beyond
  the `--layout` claim.