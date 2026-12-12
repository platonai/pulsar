---
title: "Attach Errors & Recovery"
description: "Symptom-to-recovery catalog for attach failures: unreachable or non-CDP endpoints, missing page targets, channel/browser mismatches, and stale extension sessions."
tier: catalog
---

# Attach Errors & Recovery

## Overview

Every `attach` failure mode and the command that recovers from it. The flow itself — endpoint
resolution, verification, and close semantics — is in [attach.md](attach.md); this page is the
lookup table to consult when an attach, or an already-attached session, fails.

## Quick Index

| Symptom | Recovery |
|----------|---------|
| Cannot find target browser | Verify remote debugging is enabled; check the browser is running. `attach --list` shows every local browser that does expose a debug port |
| `attach --list does not combine with --cdp` | `--list` only enumerates local browsers; drop `--cdp`/`--endpoint`/`--extension`, then attach with a printed port |
| `No local browser is running with --remote-debugging-port` | The browser was started without the flag (a running instance cannot gain one). Restart it with `--remote-debugging-port=<port>` — e.g. `chrome --remote-debugging-port=9222` or `ego --remote-debugging-port=9222` — then list again |
| No matching channel found | Verify channel name spelling; try a CDP URL or port instead |
| `Unknown browser channel for --extension: …` | The value must be one of the supported channels. A typo would otherwise behave like a default chrome request |
| `ego lite is supported over CDP only: --extension ego-lite …` | Start ego lite with `--remote-debugging-port=<port>`, then run `attach --cdp ego-lite` — there is no extension transport for it |
| `Could not find a running ego lite browser with remote debugging enabled` | ego lite writes no `DevToolsActivePort` and reports itself as Chrome over CDP, so it is found only through its own processes. Start it as `ego --remote-debugging-port=9222` (the normal profile works), then `attach --cdp ego-lite`; if it is already running without a debug port, restart it with one — a port cannot be enabled on a running instance |
| `--cdp`/`--extension`/`--endpoint` "cannot be combined" | One transport per invocation — drop the extra flag |
| `--cdp <channel>` "resolves a channel name on THIS machine, but --endpoint …" | Pass the CDP URL reachable from the server (`--cdp http://browser-host:9222`), or use the server's loopback URL if it runs on this machine |
| No CDP endpoint listening | Verify the port is correct and not blocked by a firewall |
| `CDP endpoint ... is not reachable` | Start the target browser with `--remote-debugging-port` and retry; the endpoint named in the error is not answering |
| `... answered HTTP 500 to GET /json/version` on a remote endpoint | A DevTools endpoint only accepts an **IP literal** (or `localhost`) in the `Host:` header; a name is refused as a DNS-rebinding attempt. Attach by the browser's IP (`--cdp http://<ip>:9222`) or tunnel it to `localhost` (attach.md §6) |
| `CDP endpoint ... is on another host (...) and advertised no browser-level WebSocket` | The remote endpoint cannot be driven: a non-loopback browser is attached over the socket `/json/version` advertises, and this one published none (a proxy that strips `webSocketDebuggerUrl` is the usual cause). Pass the socket explicitly (`--cdp ws://<host>:<port>/devtools/browser/<id>`) or fix the proxy |
| `... is reachable but is not a Chrome DevTools discovery endpoint (GET /json/version → HTTP 404)` | Something answered HTTP but not on the CDP discovery path — any ordinary (non-CDP) web server returns the same 404. One possibility is Chrome's built-in remote debugging (`chrome://inspect/#remote-debugging`); if that is the target, pass its browser-level socket instead: `attach --cdp ws://127.0.0.1:<port>/devtools/browser/<uuid>` (second line of `DevToolsActivePort`), or use `attach --extension` |
| `Found a running chrome browser, but it serves no CDP HTTP discovery endpoint ... port 9222 (no /json)` | Built-in-mode endpoint whose socket URL could not be discovered automatically (it was found by the port sweep, not by `DevToolsActivePort`). Pass the browser-level WebSocket explicitly, or attach through the extension |
| `CDP endpoint ws://… is not usable over its browser-level WebSocket` | The socket URL is stale or the browser is gone. Re-read the profile's `DevToolsActivePort` (the file survives the browser), or start a browser with `--remote-debugging-port` |
| `CDP endpoint ... is not reachable: request timed out` for a `wss://` URL under a provider's own path (`/browser-run`, `/cdp?token=…`) | The path heuristic read the browser-level socket as page-level and reduced it to its host:port for `GET /json`. Re-run the same attach with `--cdp-format browser` — the socket URL is then driven verbatim, path and query credential preserved. The failure message ends with this hint |
| `--cdp-format requires --cdp` / `--cdp-format … applies to a WebSocket endpoint only` | `--cdp-format` refines a `ws://` / `wss://` `--cdp` value only; a channel name, an `http(s)://` endpoint and a bare port are already unambiguous — drop the flag for those |
| `... reachable but has no page targets` / `... it lists no page target` | Open a tab in the target browser, then retry attach — the browser has nothing to navigate yet; `attach --extension` also works |
| Attached, but the reported page looks wrong | The CLI prints the real current page URL after attach; if it does not match the window you expect, the endpoint pointed at a different browser — target the correct port |
| `[ENDPOINT_WRONG_BROWSER] attach refused: channel 'msedge' …` | The channel resolved a browser of the other family (Chrome and Edge share port 9222). Nothing was bound. Name the channel you meant, or start the target browser with `--remote-debugging-port=<port>` and pass its exact endpoint |
| `Attached to the WRONG browser: the requested channel 'msedge' …` | Extension transport only: the browser that answered the relay differs from the requested channel. The session was disconnected and its local record removed; the browser keeps running. Install/enable the extension in the requested browser, then re-run the same attach |
| `Could not launch Microsoft Edge — open this URL in Microsoft Edge …` | The requested browser's executable was not found. Open the printed `chrome-extension://` URL in that browser by hand; the CLI never substitutes the other family |
| `Timed out waiting for the extension to connect` | Install/enable the Browser4 Extension in the browser named by the message, approve the connection there, and re-run |
| Attached session went stale after a disconnect | The error states the session was NOT replaced with a new browser — re-run `attach --extension …` / `attach --cdp …` explicitly, then verify with `list` |
| Extension session goes stale | All tabs closed, or the relay stayed connected while the driven tab's driver closed (the pre-command probe checks the driver's state flags too) — run `close` first, then re-attach with `attach --extension`; avoid navigating to chrome:// internal pages |
| Extension not found / not installed | Install the Browser4 Chrome Extension in the target browser first |
