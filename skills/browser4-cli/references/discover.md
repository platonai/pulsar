---
title: "Discover — One-Shot Browser Inventory"
description: "Read this when you need the full reference for `browser4-cli discover`: what each column means, the flag set, the JSON shape, and the raw `attach --list` scan behind it."
tier: catalog
---

# Discover — One-Shot Browser Inventory

`browser4-cli discover` is the one-shot entry point before any browser task: every CDP-ready
browser (with `PROFILE`, an `AUTH` tier, and the `SESSION`(s) already bound to its port), every
browser-family inventory (debug port + extension status), every managed session (health + last
URL), and a **two-dimension recommendation**. Client-side sections work with no backend and
return in seconds; the managed-sessions section is bounded to 3 s
(`BROWSER4_CLI_DISCOVER_SESSIONS_TIMEOUT_SECS`, 1–30), and the command never starts or restarts a
backend.

## Overview

One command answers "what is already here": which browsers expose CDP, which profiles they
use, which CLI sessions already drive them, and which channel to pick for this task. The
sections below cover the columns, the flags, the JSON envelope, and the raw scan behind it.

## Quick Index

- [Usage](#usage)
- [Columns: PROFILE, AUTH, SESSION](#columns-profile-auth-session)
- [Flag reference](#flag-reference)
- [The raw scan: `attach --list`](#the-raw-scan-attach---list)

## Usage

```bash
browser4-cli discover
#   == CDP-ready browsers ==
#     PORT  FAMILY  PAGES  PROFILE            AUTH  SESSION  ATTACH-VIA
#     9222  chrome  3      custom (not Browser4)  🟡 custom  ego  attach --cdp 9222
#   ... (browser inventory + managed sessions + recommendation) ...
```

`discover --for-host <host>` marks which listed CDP browser already has that host open and
puts it first in the login recommendation — an instance that already has the target open is
the profile the human last logged into. **Repeat it for a multi-site task**: each host gets its
own `Target host …: already open in port(s) …` line, and when no single browser has them all
the output says so instead of leaving you to merge two runs by hand.

```bash
browser4-cli discover --for-host weibo.com --for-host x.com
#   Target host weibo.com: already open in port(s) 9455
#   Target host x.com:     already open in port(s) 9222, 45243
#   No single browser has all 2 hosts open — ...
```

`--no-urls` drops page and session URLs from both the table and the JSON (path segments can
identify documents or accounts). `headless` is detected from argv (`--headless[=new]`), never
from the UA, and surfaces as a `⚠ N headless instance(s)` note plus
`recommendation.detectability.headless_instances`.

Once you pick a dedicated instance to reuse, the no-login section also notes which sites it
already has open: a batch job routed through it shares a browser with those tabs, and
`open --headless` keeps them apart.

When several daily browsers carry the extension, each gets its own
`attach --extension <channel>` line (Chrome and Edge are named separately — only channels the
relay actually supports are offered), so you can pick the browser that holds the site's login
instead of being told to use the first one found. A Chromium family that is installed, running
and has **no** debug port also counts as a daily browser, which keeps the "do not hijack" hint
honest even when no extension is installed.

The client-side scan (process command lines + one probe per debug port) is reused for 15 s
(`BROWSER4_CLI_DISCOVER_CACHE_TTL_SECS`, `0` disables it); a reused run says so, and
`discover --refresh` forces a fresh scan. Ports are probed concurrently, and the bounded
managed-sessions probe starts before the scan, so the command costs the slower of the two
rather than their sum.

With the global `--json` flag the same data is machine-readable: `cdp_browsers` (`port`,
`family`, `pages`, `profile`, `auth`, `attach_via`, `websocket_only`, `browser_ws_url`,
`headless`, `has_target_host`, `target_hosts`, `sessions`, `page_urls`),
`browser_inventory` (per family: `installed`, `running_processes`, `debug_ports`,
`cdp_reachable`, `cdp_identity`, `page_targets`, `extension`), `sessions`, `recommendation`
(`no_login` / `login`: `primary`, `alternatives`, `nothing_logged_in`, plus `avoid`; `for_hosts`,
`targets` (per host: `ports`), `target_open_ports`, `covering_ports`, `daily_browser_running`),
and `cache_age_secs` (`null` when this run scanned). `recommendation` is `null` with
`--no-recommend`.

## Columns: PROFILE, AUTH, SESSION

The `PROFILE` column separates three ownership cases, and only the first is 🟢:
`browser4-managed` (inside Browser4's own profile roots), `default profile` (the browser's
everyday install — 🟡 risky), and `custom (not Browser4)` (a `--user-data-dir` someone else
chose — 🟡 dedicated but its ownership is unknown). `(unknown)` means no `--user-data-dir`
was reported and cannot be treated as proof that a daily browser exists.

`AUTH` classifies ownership, not login state — for login see [auth-check.md](auth-check.md).

The **SESSION** column lists the CLI session(s) already bound to that port. Re-attach that
name (`-s ego attach --cdp 9222`) rather than creating a second session for the same browser —
see *One browser, one name* in [attach.md](attach.md).

A browser where the user enabled Chrome's built-in remote debugging
(`chrome://inspect/#remote-debugging`) carries **no** `--remote-debugging-port` flag; it is
listed from its published `DevToolsActivePort`, `PAGES` shows `ws`, and `ATTACH-VIA` names the
channel (`attach --cdp chrome`) because a bare port attach builds an HTTP endpoint that this
mode does not serve. `attach --cdp <port>` applies the same check: when the port serves no
`/json` but a `DevToolsActivePort` file publishes a browser socket for it, the socket is used
automatically. The scannable families include Brave (identified by process name — its UA
reports Chrome) and Edge under its macOS/Linux spellings (`Microsoft Edge`, `microsoft-edge`).

## Flag reference

| Flag | Effect |
|---|---|
| `--for-host <host>` | Mark and prefer the CDP browser that already has that host open; repeatable for multi-site tasks. |
| `--no-urls` | Omit page and session URLs from the table and the JSON. |
| `--refresh` | Bypass the 15 s client-side scan cache. |
| `--no-recommend` | Emit `recommendation: null` in the JSON. |
| `--json` | Machine-readable inventory (see the field list above). |

Environment: `BROWSER4_CLI_DISCOVER_CACHE_TTL_SECS` (scan reuse, `0` disables),
`BROWSER4_CLI_DISCOVER_SESSIONS_TIMEOUT_SECS` (managed-sessions cap, 1–30).

## The raw scan: `attach --list`

For only the raw CDP scan, use `attach --list` — the client-side probe that `discover` calls
internally:

```bash
browser4-cli attach --list
#   PORT   BROWSER  PAGES  CDP IDENTITY              PROFILE
#   9222   chrome   3      Chrome/141.0.7390.55      /home/me/.config/google-chrome-debug
# Attach: browser4-cli attach --cdp <port>   or   browser4-cli -s <name> attach --cdp <port>
```

The scan reads every `chrome`/`chromium`/`msedge`/`ego` process command line for
`--remote-debugging-port` (and, for `--remote-debugging-port=0`, the port published in
`<user-data-dir>/DevToolsActivePort`), then probes each distinct port so a stale flag cannot
look usable. `--json` reports the same rows under `browsers` (`port`, `endpoint`, `family`,
`reachable`, `browser`, `page_targets`, `user_data_dir`). `--list` is client-side only — it
never starts the backend, creates a session, or attaches — and cannot be combined with
`--cdp`, `--endpoint` or `--extension`; combining them is refused rather than silently
ignoring the transport flag.

A browser that is **not** listed was started without the flag. Restart it with
`--remote-debugging-port=<port>` (Chrome refuses the flag on its default profile, so add a
separate `--user-data-dir`), and remember that a `--cdp` browser therefore has its own
profile — use `attach --extension` when you need your everyday logins.