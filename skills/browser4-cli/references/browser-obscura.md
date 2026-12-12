---
title: "obscura — capability notes (not E2E verified)"
description: "Required reading before using obscura with Browser4. What the resolver configures, how its built-in stealth differs from Browser4's injection, and which capabilities are still unverified."
tier: procedure
---

# obscura — capability notes (not E2E verified)

> **Verification status: resolver integrated, not E2E verified in Browser4.**
> The notes below come from the resolver (`ObscuraBinaryResolver`) and vendor
> documentation, not from a full Browser4 E2E run. Do **not** copy lightpanda's
> limits to obscura: HTTP-status reporting and accessibility-tree support are
> **unverified** here. Probe them before relying on them (see
> [non-standard-browsers.md](non-standard-browsers.md#how-to-probe-a-new-engine-before-relying-on-it)).

obscura is a Rust headless browser with its own engine plus V8 for JavaScript,
exposing CDP. Vendor claims (not measured here): a single dependency-free binary
and roughly 30 MB memory. It is **not** Chromium.

## Quick Start

- Managed backend channel: `browser.channel=obscura` (aliases:
  `obscura-browser`, `obscura-headless`). The resolver starts
  `obscura serve --host … --port … --allow-private-network --allow-file-access`.
- Binary lookup: `obscura.path` first, then `PATH`, then common install
  locations (`cargo install obscura`, or the GitHub release).
- An already-running CDP server can be attached with
  `attach --cdp '<ws-url>' --cdp-format browser --create-tab`.

The resolver always enables `--allow-private-network` and `--allow-file-access`:
Browser4 connects to the CDP server over loopback, so blocking private networks
would block the client itself.

```bash
browser4-cli goto "https://example.com"
browser4-cli eval "() => document.title"
```

## When to Use

Use obscura when a probe passes and you want its built-in anti-detection layer
instead of Browser4's injected stealth. Its HTTP-status reporting and
accessibility-tree support are unverified, so do not build a workflow on either
until you have measured them.

## How It Works

### Stealth: do not double-inject

`stealthInjectable = false`: obscura has its own anti-detection layer. Browser4
does **not** inject its stealth script, avoiding two overlapping stealth
implementations. Enable the engine's layer with `obscura.stealth=true` when
needed.

## Patterns

### Safe starting loop

```bash
browser4-cli goto "https://example.com"
browser4-cli eval "() => document.title"
browser4-cli htmlsnapshot get all text "body"
browser4-cli snapshot --stdout        # does this engine expose refs?
```

Record the probe results in this document when they are measured.

## Flags

Resolver options (`obscura.*`):

| Key | Default | Effect |
|---|---|---|
| `obscura.path` | — | Explicit binary path. |
| `obscura.stealth` | `false` | Adds `--stealth` (random UA/viewport, tracker blocking, hides webdriver). |
| `obscura.proxy` | — | HTTP or SOCKS5 proxy passed to `--proxy`. |
| `obscura.log-level` | — | Passed to `--log-level`. |

## Errors & Recovery

Unverified — probe before use:

- HTTP status: do not assume it is accurate (or that it is always `200`).
  Probe a 404 and a bad host.
- Accessibility tree: `snapshot` / refs may work; run `snapshot --stdout` first.
  Until verified, use CSS selectors and content assertions.
- Screenshots, downloads, dialogs, `networkidle`, and the vendor's memory/startup
  claims.