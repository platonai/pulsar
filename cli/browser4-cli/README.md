# Browser4 CLI (development)

Rust CLI binary for controlling a [Browser4](https://github.com/platonai/Browser4) server.
See [`cli/README.md`](../README.md) for the user-facing documentation.

## Running from source

```bash
# From the repo root (omit --quiet to see build status):
cargo run --quiet --manifest-path cli/browser4-cli/Cargo.toml -- <command>

# From this directory:
cd cli/browser4-cli && cargo run --quiet -- <command>
```

The backend server starts automatically in dev mode. Build the CLI with `cargo build` (debug) or `cargo build --release` (optimized). Add `--quiet` to `cargo run` to suppress "Finished" / "Running" build-status lines.

### Several checkouts at once (development mode)

Running the CLI from inside a Browser4 checkout (a directory with `ROOT.md` +
`pom.xml`) puts it in **development mode**, which keeps parallel checkouts —
`Browser4-4.13`, `Browser4-4.14`, git worktrees — from fighting over one port
and one state directory:

| | Installed / production | Development (source checkout) |
|---|---|---|
| Backend port | `18182` | first free port from **`8282`** upward (8282, 8283, …) |
| CLI state, sessions, config | `~/.browser4/` | `~/.browser4/workspaces/<checkout>-<hash>/` |
| Backend app data | `~/.browser4` | `…/app-data/` — browser profiles (`--user-data-dir`), H2/WebDB data, agent memory |
| Browser prototype | `~/.browser4/browser/chrome/prototype` | linked (junction/symlink) to the global prototype — shared seed state for `SEQUENTIAL`/`TEMPORARY` contexts |
| LLM config (`config/conf-enabled`) | `~/.browser4/config` | linked (junction/symlink) into the workspace app data — still one source of truth |
| AOT cache | shared | per checkout (no cross-checkout invalidation) |
| `browser4-cli stop` | stops every managed backend | stops **only this checkout's** backends (`kill all` stays global) |

The per-checkout AOT cache is keyed by bundle tag + jar list + JVM flags, so a
dev rebuild that changes the jar list/sizes retrains once in the background
(~1–3 min, non-blocking); the first backend start after that uses it.

So with 4.13 already serving on 8282, a command in 4.14 picks 8283
automatically; each checkout remembers its own port, and both can run and be
tested side by side — including **two headed browsers at once**, because each
backend owns its app data root and therefore its own Chrome profile directory
(the default `browser.profile.mode=DEFAULT` profile is per workspace in
development mode). Precedence for the server URL is unchanged:

```
--server / BROWSER4_CLI_SERVER  >  config set server  >  this checkout's dev port
```

`BROWSER4_CLI_SERVER` and `BROWSER4_CLI_SESSION` are **top-level defaults**: they are
applied once, to the CLI's own command line, and never to the payload a `loop` forwards.
The only way to point a run at another backend stays the top-level `--server`. The unit
tests are expected to pass with either variable exported
(`cargo test --lib`, `cargo test --bin browser4-cli`). Tests that assert on argv
semantics call `parse_global_flags_no_env()` (or the shared `crate::test_env` lock
directly), so an exported variable can neither change an assertion nor race a test
that sets it on purpose.

Escape hatches: `--server <url>` (or `config set server <url>`) targets a
specific backend, `BROWSER4_CLI_FORCE_REMOTE_BUNDLE=1` disables development mode
entirely (production ports and the flat `~/.browser4` state), and
`BROWSER4_CLI_STATE_DIR=<dir>` pins one shared state directory. `browser4-cli
status` prints the workspace app data root in use; the backend keeps using the
shared `~/.browser4` if that root cannot be prepared (the CLI warns and says so).

The **backend data root** itself — where Chrome profiles, WebDB/H2, crawl
checkpoints, agent task logs and knowledge store actually live — is controlled
by JVM system properties (see `docs/config.md` § Storage):

- `-Dbrowser4.data.root=<path>` — canonical root (4.17+). This IS the root.
- `-Dapp.data.dir=<path>` — legacy AppContext root.
- `-Dbrowser4.data.dir=<path>` — legacy scheme, treated as **parent** of `.browser4/`.
- Default: `~/.browser4/`.

Use `browser4-cli relocate data --target <new-path> --env-user` to move an
existing installation; `browser4-cli doctor` (default output) shows every
subsystem's resolved path. Dev mode injects `-Dbrowser4.data.root=<state>/app-data`
per checkout so they don't collide. `BROWSER4_SERVER_OPTS` appends to, not
replaces, the CLI's own JVM flags, and explicit `-Dbrowser4.data.root=...` there
wins (append order at JVM launch — last one wins).

### Dev mode only serves the checked-out code

Dev mode only ever serves the checked-out code: an already assembled runtime bundle
is reused as-is while it matches the checkout. A bundle built from a different
project version makes the command **refuse to start** with a non-zero exit —
printing the detected reason, the bundled/checked-out versions, the bundle's build
time and the exact rebuild command; a checkout whose sources merely look newer than
the bundle jars is rebuilt before the server starts. Rebuild it with
`powershell -ExecutionPolicy Bypass -File browser4-apps/browser4-bundle/build-runtime-bundle.ps1`
(`pwsh -File …` on Linux/macOS) or re-run with `BROWSER4_CLI_FORCE_REBUILD_BUNDLE=1`.
The single opt-out for deliberately testing an older backend is
`BROWSER4_CLI_ALLOW_STALE_BUNDLE=1` (the warning stays, and `status` / `doctor`
report the skew). See [CLI install & upgrade](../../docs/cli-install-upgrade.md#dev-mode-the-backend-must-match-the-checkout).

## Commands

### Browser sessions

| Command | Description |
|---|---|
| `open [url]` | Open a browser session or refresh the saved one if it is no longer active. `--headed`/`--headless` pick the display mode, `--display-mode GUI\|HEADLESS\|SUPERVISED` is the same choice in the backend's own spelling (exclusive with the boolean pair), `--channel chrome\|brave\|ego-lite\|cloakbrowser` picks the managed browser (Chrome by default), `--max-open-tabs <n>` caps the session's tabs, `--profile-mode`/`--profile`/`--interact-level` tune the rest, `--fresh` starts over instead of reconnecting |
| `close` | Close the browser. Reports what actually happened: the backend's tri-state (`browserTerminated` true/false/null) decides whether “terminated” is printed, and survivors are named |
| `disconnect` | Alias of `close`, for an attached session: it detaches from the external browser (whose tabs this session was driving are closed) instead of pretending to terminate it |
| `list` | List browser sessions with their status and next-open behavior. `--all` adds a Workspace column covering the sessions persisted by every other checkout; `--verbose` lifts the URL/Session-ID column caps |
| `close all` | Close all browser sessions without stopping the Browser4 backend |
| `kill all` | Forcefully stop the Browser4 backend and kill all browser processes |
| `stop` | Gracefully stop the Browser4 server |
| `status` | Show Browser4 server status (version, port, health) |

### Navigation

| Command | Description |
|---|---|
| `goto <url>` | Navigate to a URL, auto-opening or refreshing the session when needed |
| `go back` | Go back to the previous page |
| `go forward` | Go forward to the next page |
| `reload` | Reload the current page |

### Keyboard

| Command | Description |
|---|---|
| `press <key> [ref]` | Press a key on the focused element or an optional target ref. `--verify`, `--follow` (detect new tabs) |
| `key <key> [ref]` | Alias of `press` (agent-browser compatibility) |
| `keyboard <key> [ref]` | Alias of `press` (agent-browser compatibility) |
| `type <text> [ref]` | Type text into the focused element or an optional target ref. `--method auto\|chars\|exec` (needs a target ref): `auto` (default) per-character for short text, one `execCommand('insertText')` bulk insert for long/multi-line text; `chars`/`exec` force either mode |
| `keydown <key>` | Press a key down on the keyboard |
| `keyup <key>` | Press a key up on the keyboard |
| `fill <ref> <text>` | Replace an editable element's content — works on framework-controlled inputs (React value trackers) and rich-text `contenteditable` editors. The write is read back: a dropped write fails, and `--verify` also fails when the editor rewrote the text |

### Mouse

| Command | Description |
|---|---|
| `click <ref> [button]` | Perform click on a web page. `--count <n>` clicks n times in one call (2 = double click, 3 = triple click; not with `--modifiers`), `--modifiers`, `--follow` (detect new tabs), `--auto-dismiss-dialogs` |
| `dblclick <ref> [button]` | Perform double click on a web page. `--modifiers`, `--follow` (detect new tabs) |
| `hover <ref>` | Hover over element on page |
| `drag <startRef> <endRef>` | Perform drag and drop between two elements |
| `mousemove <x> <y>` | Move mouse to `(x, y)` in main-frame viewport CSS pixels (not screen coordinates; does not move the OS cursor). A coordinate outside the viewport means "leave the page"; coordinates go stale when the page scrolls. `--no-snapshot` skips the automatic snapshot |
| `mousedown [button]` | Press mouse down |
| `mouseup [button]` | Press mouse up |
| `mousewheel <dx> <dy>` | Scroll mouse wheel |
| `scroll <direction> <pixels>` | Scroll the page in a given direction (up, down, left, right) |

### Core

| Command | Description |
|---|---|
| `snapshot` | Capture page snapshot to obtain element refs. Supports `--boxes`, `-i`/`--interactive` (interactive-**only**: buttons/links/inputs/`cursor:pointer` — draggable and hover-only targets lose their refs, so use `-v 0` for those), `-u`/`--urls`, `-c`/`--compact`, `-d`/`--depth <n>`, `--selector <sel>`, `--raw`, `--stdout`. `--stdout`/`--raw` paginate large trees at 2000 lines/page by default (truncated output appends a hint to stdout when piped; footer goes to stderr) — use `--page N`, `--page-size N`, or `--all`/`--page-size 0` for the complete tree |
| `get <mode> <selector> [name]` | Extract data from a page element (text, html, box, styles, property, attr) |
| `eval [expression] [ref]` | Evaluate JavaScript expression on page or element |
| `wait [target]` | Wait for a condition: element, time, text, URL pattern, page load, or JS expression |
| `select <ref> <val>` | Select an option in a dropdown |
| `check <ref>` | Check a checkbox or radio button |
| `uncheck <ref>` | Uncheck a checkbox or radio button |
| `focus <selector>` | Focus an element (CSS selector or ref) |
| `is visible\|enabled\|checked <selector>` | Assert element visibility, enabled-ness, or checked state (`is visible #submit`) |
| `scrollintoview <selector>` | Scroll an element into the center of the viewport |
| `pushstate <url>` | Push a history entry via `history.pushState` without reloading |
| `highlight <selector>` | Outline an element and scroll it into view (debug aid) |
| `dialog accept [prompt]` | Accept a dialog |
| `dialog dismiss` | Dismiss a dialog |
| `dialog status` | Report whether a native JS dialog is pending (type + message) |
| `errors` | List console errors only (alias of `console --min-level error`) |
| `resize <w> <h>` | Resize the browser window |
| `delete data` | Delete session data |
| `upload <ref> <file> [file...]` | Upload one or more local files to a page file input (target must be an `<input type="file">`; paths must be readable by the browser process — remote backend: resolved on the backend host; supports multi-file and `--no-snapshot`) |

### Save as

| Command | Description |
|---|---|
| `screenshot [ref]` | Screenshot of the current page or element |
| `pdf` | Save page as PDF |

### Tabs

| Command | Description |
|---|---|
| `tab list` | List all tabs with index, GUID, title, and URL |
| `tab new [url]` | Create a new tab |
| `window new [url]` | Create a new browser window (equivalent to a new tab) |
| `tab close [index]` | Close a browser tab. Use `--guid <guid>` for GUID-based close |
| `tab select <index>` | Select a browser tab. Use `--guid <guid>` for GUID-based select |

### Frames (iframes)

| Command | Description |
|---|---|
| `frames` | List the page's frame tree: names, urls, depth, and the active frame |
| `frame <target>` | Scope subsequent element commands (`click`, `fill`, `type`, `is visible`, …) into an iframe. Target forms: snapshot element ref of the iframe (`e12`, `backend:123`), iframe CSS selector (`#pay-frame`), frame name, frame id, or URL fragment from `frames` |
| `frame main` | Return to the main document (also automatic after navigation) |

Same-origin iframes are fully supported; cross-origin iframes (out-of-process
frames) are not supported in this version — `frames` cannot see them and
`frame` on one fails with an actionable error. See
[`skills/browser4-cli/references/frames.md`](../../skills/browser4-cli/references/frames.md).

### DevTools

| Command | Description |
|---|---|
| `cdp <method> [--json <params>]` | Send an arbitrary CDP command |
| `set geo --lat <lat> --lon <lon> [--accuracy <m>]` | Emulate geolocation (`Emulation.setGeolocationOverride`) |
| `set offline [on\|off]` | Emulate offline mode (`Network.emulateNetworkConditions`) |
| `set headers --json '<json>'` | Set extra HTTP headers (`Network.setExtraHTTPHeaders`) |
| `set media --color-scheme <light\|dark\|no-preference>` | Emulate `prefers-color-scheme` (`Emulation.setEmulatedMedia`) |
| `set device --width <px> --height <px> [--dpr <n>] [--mobile]` | Emulate device metrics (`Emulation.setDeviceMetricsOverride`) |
| `vitals`, `web vitals` | Measure Core Web Vitals (LCP, CLS, INP, FCP, TTFB) via injected web-vitals lib |
| `profiler start` | Start the V8 CPU profiler (`Profiler.enable` + `Profiler.start`) |
| `profiler stop [--file out.cpuprofile]` | Stop the profiler and save the `.cpuprofile` file |

### Download

| Command | Description |
|---|---|
| `download [--dir <path>] [--behavior allow\|deny]` | Configure the browser download folder (`Browser.setDownloadBehavior`) |
| `wait --download [--dir <path>] [--timeout <ms>]` | Poll the download directory until a download completes. Success means "some non-partial file exists and no `.crdownload`/`.tmp`/`.part` file does", so a directory that already contains a file reports completion instantly — point it at an empty directory (or clean it first) |

### Network inspection, HAR & routing

| Command | Description |
|---|---|
| `network requests [--filter <text>] [--type <csv>] [--method <m>] [--status <s>] [--clear]` | List tracked requests of the active tab (CDP `Network` domain, enabled lazily) |
| `network request <id>` | Full detail of one request, including the response body (fetched on demand) |
| `network har start [--content none\|text\|all]` | Start a HAR recording session; capture response bodies per content mode |
| `network har stop [path]` | Stop recording; print the HAR JSON or write it to a `.har` file |
| `network route <pattern> --body <text>\|--abort [--content-type <mime>] [--resource-type <csv>]` | Intercept matching requests via CDP `Fetch` (mock or fail them) |
| `network unroute [pattern]` | Remove routes; without a pattern, disable Fetch interception |

Full guide: [`skills/browser4-cli/references/network.md`](../../skills/browser4-cli/references/network.md).

### Browsers

| Command | Description |
|---|---|
| `profiles list` | List browser profile (context) directories under `~/.browser4/browser/chrome` |
| `star` | Star the Browser4 repository as yourself. With the GitHub CLI (`gh`) signed in, the star is written through the GitHub REST API after one confirmation — `--gh` skips the confirmation for scripts you drive, `--no-gh` never uses the CLI. Without a signed-in `gh` it opens the repository in the browser you are already logged into: the attached browser, otherwise (once, after asking) a local browser started with `--remote-debugging-port`, otherwise your default browser, where you click Star yourself. `--check` reads the state from the API (or a repo tab in an attached browser) without opening anything, `--wait <seconds>` bounds the click wait, `--no-open` prints the URL without touching a browser or the API, `--dismiss` turns the periodic reminder off |

### Storage

| Command | Description |
|---|---|
| `state save [filename]` | Save cookies and localStorage to a JSON file |
| `state load <filename>` | Load cookies and localStorage from a JSON file |
| `cookie list` | List browser cookies |
| `cookie get <name>` | Get a cookie by name |
| `cookie set <name> <value>` | Set a browser cookie |
| `cookie delete <name>` | Delete a browser cookie by name |
| `cookie clear` | Clear all browser cookies |
| `localstorage list` | List localStorage entries |
| `localstorage get <key>` | Get a localStorage value by key |
| `localstorage set <key> <value>` | Set a localStorage value |
| `localstorage delete <key>` | Delete a localStorage entry |
| `localstorage clear` | Clear localStorage |
| `sessionstorage list` | List sessionStorage entries |
| `sessionstorage get <key>` | Get a sessionStorage value by key |
| `sessionstorage set <key> <value>` | Set a sessionStorage value |
| `sessionstorage delete <key>` | Delete a sessionStorage entry |
| `sessionstorage clear` | Clear sessionStorage |

To reuse your **system browser's** logged-in state in a Browser4-managed
session: `attach --extension` (or `attach --cdp`) → `state save <file>` →
`open --fresh` → `state load <file>`. Full-profile copies (history, passwords,
extensions) are also possible via `open --profile` or PROTOTYPE mode. See
[browser-state-import.md](../../skills/browser4-cli/references/browser-state-import.md).

### Agent

| Command | Description |
|---|---|
| `extract <instruction>` | Extract data from the current page. Without `--schema` the result is always the fixed `{title, content, links}` envelope — the instruction shapes the text inside `content`; pass `--schema` (JSON Schema or `{"fields":[…]}`) to get named top-level fields |
| `agent run <task>` | Run an autonomous agent task (async, returns task ID). `--wait` blocks for the result; `--wait-timeout <seconds>` tunes the wait window (default 600). `--follow` streams the task's steps (tool calls, the model's per-step purpose as `» Intent: …`, model text, slow/failed tools) plus a throttled `budget <charged> / <limit> (<pct>) · cache <read> (<pct>)` line (cache-miss accounting; 80% warns once, 100% prints the abort line) and ends with the result — Ctrl+C cancels the task; `--ndjson` emits that stream as one JSON object per line. `-i` opens an interactive session: tasks one after another, and a line typed while a task runs steers it at the next model round — never queued as a second task (`/help` lists `/status`, `/stats`, `/goal`, `/resume`, `/cancel`, `/result`, `/new`, …; `/stats` reports the run's LLM rounds/requests, token usage (prompt-cache reads/writes and hit rate included when reported) and tool calls; `/goal` prints the goal the engine pins into every model request together with the plan the run committed to and the steps it still owes, and `/goal <text>` replaces that target mid-run (no tool or prompt reaches it, so a run can never move its own goal; an unattended task is only moved by an operator's explicit API call); `/intent [on|off]` and `/tools [on|off]` switch the live view's two families of rows (the model's per-step purpose line — off also stops asking for it, so it costs no tokens — and the tool call/result lines); a budget abort offers a numbered "continue" with the cache-miss cap doubled, and every finished task is followed by 2–3 numbered predicted next *tasks* — the model's own `nextSuggestions` first, then what the payload left open (files to review/test/commit, findings to dig into, a failure to diagnose) — never a menu of CLI commands). Tasks of one session build on each other: each new task carries a `## Session context` block holding the **actual conversation** of the earlier tasks (what was asked, the model's messages, every tool call with its result, your steering lines, and each task's outcome with its files and workspace); when the transcript crosses `browser4.agent.session.contextTokens` (24000 by default) the model compacts it with a dedicated compression instruction into about `browser4.agent.session.memoryTokens` (2000), keeping the instructions as worded, decisions, paths, files/workspace, numbers and outcomes and adding no goals or priorities of its own (`browser4.agent.systemPrompt.*` supplies operator guidance). `/new` starts a deliberately fresh context. The conversation is persisted per session (12 h TTL, `browser4.agent.session.contextTtlMinutes`), so a backend restart does not reset it; an `-i` started without `-s` uses its own `interactive-<hash>` session instead of the backend DEFAULT pool, and a steering line that arrives after the last model round prints `⚠ steering not delivered` and is kept for the next task. `/result [--json] [--full]` re-prints the last payload — `--json` as pretty-printed JSON, `--full` with nothing folded. A backend hiccup or an unreadable step never ends the live view: `-i` keeps following a task that still runs and skips the one unreadable step. Task type is browser by default; `--coding` explicitly marks a pure file/build task (never auto-detected). `--access <preset>` (`full`/`write`/`read-build`/`read`) narrows that task's coding tools — `read-build` keeps reads and the project build but refuses file edits and the shell; the preset is reset when the task ends. `--add-dir <folder>` grants this task an extra **existing** folder besides its workspace (repeatable): readable, writable and usable as a shell working directory, with a relative path resolved against your shell directory and `~` as your home. The folder must exist on the backend machine, OS credential stores stay refused, `--access` still bounds what may be written there, and `--resume` inherits the grant. In `-i`, `/add-dir <folder>` grants one mid-session and `/dirs [clear]` lists or drops the grants. `--workspace <dir>` runs this task **in place** in an existing directory you name instead of a per-task workspace: the agent reads and writes there directly, nothing is copied in or merged out, Browser4 never creates, archives or sweeps the folder, and `--coding` too runs in place (no worktree, no merge — which is why the backend's own coding checkout is refused there); it cannot be combined with `--resume` or `--shared-workspace`, and in `-i` it applies to every task of the session (the banner names it). Reads are wider than writes: Browser4's own data root (`~/.browser4` — logs, task data, its `tmp/`), the source checkout and any `-Dbrowser4.agent.readPaths=<dirs>` folder are readable from every task but stay read-only, while the OS credential stores (`~/.ssh`, `~/.aws`, `~/.gnupg`, `~/.config/gcloud`) stay refused (`coding.permissions` prints the roots in effect). A refused step is not a dead end: the agent calls `coding.requestAccess(effect, target)`, gets a pending requestId back immediately (it never blocks the task) and is approved by an operator via `POST api/agent/<taskId>/access/<requestId>/approve`; `denyTools`, protected paths and the workspace boundary are never approved away. Without a TTY nobody can answer an approval, so an unattended run starts from the backend's unattended default (`full`, network on) instead of the server-wide preset — `browser4.agent.access.unattended` overrides it, and a watched `-i` session on a TTY keeps `browser4.agent.access`. Each task runs in its own workspace (`--shared-workspace` opts into the old shared one; `--resume <id>` continues the interrupted task's); `--token-budget <n>` caps THIS task (0 = unlimited) without changing the backend default (`config set agent.token.budget.total <n>`). Extra positional arguments are rejected — quote the task. |
| `agent status <id>` | Check a task — the shared status envelope (`status`: `queued`/`running`/`done`/`failed`/`cancelled`, plus `statusCode`, `message`, `errorCode`, `effectiveTokenBudget` and the agent's step count). `done`/`failed`/`cancelled` are terminal; an unknown id answers `statusCode: 404` with the reason and exits non-zero. A run blocked on `system.askUser` stays `running` and carries `pendingQuestion` (`questionId`, `question`, `options`, `allowFreeText`, `expiresAt`). |
| `agent answer <id> <text> [--question-id <qid>]` | Answer the question a run is waiting on. `--question-id` (from `agent status`) makes a late answer refused (`409`) instead of landing on the next question; in `agent run -i` use `/answer <text>` (a plain line still steers). The answer grants no access; an unanswered question returns `not answered: timeout` / `task cancelled` without failing the task. |
| `agent result <id>` | Get a completed task's result: its summary plus the agent's `keyFindings`, `filesChanged` (only files THIS run wrote), `problems`, `errorCode`/`resumable` and the `workspace` its deliverables live in. Human output renders them as sections (Summary / Key findings / Files written / Problems / Data); `--json` keeps the raw envelope. A failed or cancelled task exits non-zero after printing the payload (use `--allow-failed` to exit 0); the verdict line names the cause and the `--resume` command. |
| `agent list` | List tracked agent tasks with the same statuses (refreshed from the backend on every call); `--clear` untracks the finished ones. |

### Swarm

| Command | Description |
|---|---|
| `swarm create` | Create a swarm scrape session with parallel browser contexts |
| `swarm submit [url]` | Submit URL(s) or X-SQL payloads as scrape jobs (`--seed-file`, `--load-options`, `--batch-id`, `--wait`, `--wait-timeout`) |
| `swarm query <url>` | Submit an X-SQL query to extract structured data from a loaded webpage |
| `swarm status <id>` | Check the status of a scrape job |
| `swarm result <id>` | Get the result of a completed scrape job |
| `swarm list` | List tracked tasks with STARTED / FINISHED / DURATION (`--batch <id>`, `--status <state>`, `--json`) |

Every `swarm submit` / `swarm query` invocation is a **batch**: the CLI mints a
batch id (or takes `--batch-id <id>`), stamps it on every task and prints it, so
the submission can be inspected afterwards with `swarm list --batch <id>` — e.g.
`swarm list --batch <id> --status failed --json` prints exactly the URLs that
failed, with each task's `duration_ms`.

### Scrape

| Command | Description |
|---|---|
| `scrape --formats <list>` | One page capture → many outputs in a single document (`-f` is the short form of `--formats`) |
| `scrape formats` | List every accepted format id, whether this build can deliver it, and why not |

Asking for several outputs one command at a time means one page load each, and the
answers can describe different page states. `scrape` captures the page **once** and
derives every requested format from that one capture, so `markdown` and `links`
cannot disagree about what the page said:

```bash
browser4-cli scrape --formats "markdown,links,images"
browser4-cli scrape --formats '["markdown",{"type":"deterministicJson","sql":"select dom_first_text(dom, \'h1\') as title"}]'
browser4-cli open "https://example.com/post" && browser4-cli scrape --formats "markdown"
```

`scrape` takes **no URL argument**: every read in this family targets the session's
active page (`html_snapshot export` does not even accept one), so a request-level URL
could only have been recorded in `metadata.sourceURL` while the content came from
whatever the tab was showing — a document about the wrong page. `open` the page you
mean, then scrape it.

`-f` is the short form of `--formats`. Pass `--no-main-content` to derive markdown
from the whole cleaned page instead of the readable article.

The response is one document whose `metadata` carries `captureId` and `captureTime`
— there is exactly one of each per response, which is how you can tell the capture
was shared — plus `formatsRequested` and `formatsDelivered`:

```json
{
  "url": "https://example.com/",
  "markdown": "…",
  "links": ["https://iana.org/help/example-domains"],
  "metadata": {
    "captureId": "https://example.com/",
    "captureTime": "2026-10-06T03:00:23.582Z",
    "formatsRequested": ["markdown", "links"],
    "formatsDelivered": ["markdown", "links"]
  }
}
```

Available in a stock install: `markdown`, `html`, `rawHtml`, `links`, `images`,
`attributes`, `deterministicJson`, `readability`, `screenshot`, `pdf`. `branding`,
`product`, `menu` and `highlights` need a plugin contributor; the rest are later
phases. Run `browser4-cli scrape formats` for the authoritative answer for your build.

`screenshot` and `pdf` are the two formats that need the live tab, and the only ones
that write a file. The file is always written to the backend's temporary tree — PNGs
under `web/screenshot`, PDFs under `web/pdf` — and the `screenshot` / `pdf` field holds
that local path; add `"base64": true` to the format entry to also get the bytes in
`screenshotBase64` / `pdfBase64`:

```bash
browser4-cli scrape --formats '[{"type":"screenshot","fullPage":true,"base64":true}]'
browser4-cli scrape --formats '[{"type":"pdf","base64":true}]'
```

The path is on the **backend's** machine. Pass `--output <dir>` (`-o`) and the CLI
fetches each file and prints the document with the local paths:

```bash
browser4-cli scrape --formats "screenshot,pdf" --output ./out
# → "screenshot": "./out/screenshot-<ts>-<rand>.png", "pdf": "./out/pdf-<ts>-<rand>.pdf"
```

From another host, fetch a single artifact by name — only a name is accepted, never a
path:

```bash
curl -o shot.png "http://backend:18182/api/scrape/media/screenshot-<ts>-<rand>.png"
```

**A format that produced nothing is not a failure.** A page with no `<img>` yields an
empty `images`, which is omitted from the JSON while still appearing in
`formatsDelivered` — that is how "requested, produced nothing" is told apart from
"not requested". A format this build cannot deliver appears in neither and is named
in `warning`, and the rest of the response is still returned. Pass `--strict` when a
missing format should stop the job instead: the exit code becomes non-zero and the
message names the reason and the code to act on (503 unavailable here, 502/504 ran and
failed, 400 not honourable).

> **Quote a comma-separated list.** In PowerShell an unquoted `markdown,links,images`
> is three arguments, so `--formats` receives only `markdown` and the request still
> succeeds — the response's `formatsRequested` is the tell. Write
> `--formats "markdown,links,images"`.

### Crawl

| Command | Description |
|---|---|
| `crawl [url]` | Crawl from a URL or seed file, with optional X-SQL extraction |
| `crawl list` | List all tracked crawl tasks and their status |
| `crawl resume <id>` | Continue an interrupted crawl from its checkpoint (no repeat requests for URLs that already succeeded) |

Every seed — the positional `url` and each `--seed-file` line — must be an absolute URL: an
http(s) URL or a `file:///` path. A value the crawl could never fetch (`formats`, `example.com`,
`htps://…`) is refused before the task is submitted, naming the seed and, for a seed file, the
line it came from:

```text
Error: Invalid crawl URL 'formats' (urls.txt line 4): expected an absolute http(s) or file:/// URL such as https://example.com/page.
```

`crawl` collects its units (one per seed URL) concurrently by default — each unit
runs on its own browser tab leased from the driver pool. Use `--parallel <n>` to
bound how many run at once (`--parallel 1` restores the strictly sequential
crawl), and read the completion report to see the budget used and the peak number
of units that actually overlapped:

```bash
browser4-cli crawl --seed-file urls.txt --depth 0 --parallel 8 --refresh
```

A crawl interrupted by a backend restart, a crash, or the server-side `--timeout`
budget is reported as `Interrupted` (never as a phantom `Processing`) and keeps a
checkpoint of its work state. Continue it instead of re-crawling:

```bash
browser4-cli crawl list --status interrupted
browser4-cli crawl resume 3f1c-…          # same task id, already-fetched URLs skipped
browser4-cli crawl resume 3f1c-… --retry-failed
```

Automatic resume at startup is **off** by default (`crawl.autoResume=false`).
Details: [Crawl checkpoint & resume](../../docs/crawl-checkpoint-resume.md).

### Snapshot

| Command | Description |
|---|---|
| `htmlsnapshot` | Short form of `htmlsnapshot capture` — serialize the live page into the page store and return metadata (the same capture every htmlsnapshot command runs) |
| `htmlsnapshot capture` | Serialize the live page into the page store and return metadata (overwrites the stored copy of the tab's normalized URL) |
| `htmlsnapshot get <field> [selector] [name]` | Extract elements from a FRESH snapshot of the active page (text, textcontent, html, attr) — the tab is captured first, then read. `--expires <dur>` serves the stored snapshot instead while it is younger than the window |
| `htmlsnapshot query [url]` | Run X-SQL against a fresh snapshot of the active page (captured first), or against an explicit URL's stored page — a URL the tab does not show is never captured. `--expires <dur>` queries the stored snapshot of the active page instead |
| `htmlsnapshot export` | Export a fresh snapshot of the active page to a local file (--clean strips scripts/styles/non-standard attrs; --expires <dur> exports the stored snapshot instead) |
| `htmlsnapshot summary [--algorithm <id>]` | Generate a compressed Web Page Summary Index (WPSI) from a fresh snapshot of the active page — `--algorithm` selects an installed algorithm (--expires <dur> for the stored snapshot) |
| `htmlsnapshot algorithms` | List installed summary algorithms (built-in `wpsi` plus plugin-contributed ids); no page required |
| `htmlsnapshot grep [OPTIONS] <pattern>` | Search a fresh snapshot of the active page's HTML with regex patterns and grep-style output (--expires <dur> searches the stored snapshot) |
| `htmlsnapshot inspect [selector]` | Discover CSS selectors over a fresh snapshot of the active page (--expires <dur> inspects the stored snapshot) |
| `htmlsnapshot readability [url]` | Extract the main article content with a Readability-style heuristic (no LLM) — the active page, or that URL's own stored copy (--expires <dur> for the active page's stored snapshot) |
| `generate locator <ref>` | Generate a unique CSS selector path for an element |
| `diff snapshot [before] [after]` | Diff two saved accessibility snapshots (defaults to the two most recent) |

### Skills

| Command | Description |
|---|---|
| `skills` | List all bundled skill names with file counts |
| `skills list` | Same as `skills` — list all bundled skill names |
| `skills get <name>` | Output a skill's SKILL.md content |
| `skills get <name> --full` | Include all reference files and extra documentation |
| `skills get --all` | Output every bundled skill concatenated |
| `skills path [name]` | Print the skills directory path (or path to a specific skill) |

Skills are AI agent instruction files bundled into the CLI binary at compile time. The bundled content always matches the installed CLI version. Set `BROWSER4_SKILLS_DIR` to override the skills directory path. Skill files are unpacked to the versioned installation directory during `browser4-cli install` and refreshed by `upgrade`; unpacking is idempotent (unchanged files are skipped), so re-running is cheap. `install` / `upgrade` also copy the bundled skills into `~/.agents/skills` so AI agents (e.g. Codex) can load them automatically (override with `BROWSER4_AGENTS_SKILLS_DIR`) — by default only the `browser4-cli` skill is copied there (`skills unpack <dest>` unpacks everything into a directory of your choice).

### webminer (WebMiner)

`webminer` runs the [WebMiner](https://github.com/platonai/web-miner) ML clustering tool on local HTML files — no Browser4 server and no PowerShell needed. It installs, updates, and launches `scent-miner.jar` natively (Java 17+ is auto-detected: `JAVA_HOME` → Browser4 runtime bundle JRE → common paths → `PATH`).

| Command | Description |
|---|---|
| `webminer` | Show installed version, Java 17+ status, and subcommand list |
| `webminer install [version]` | Download and install the latest release (or a specific tag) to `~/.scent/webminer` with SHA-256 verification (GitHub → OSS mirror fallback) |
| `webminer update` | Update to the latest release |
| `webminer version` | Show installed and latest available versions |
| `webminer uninstall` | Remove the installed release |
| `webminer run example` | Download the sample dataset and run the full pipeline (needs 7-Zip) |
| `webminer all <html-dir>` | Full pipeline (encode → cluster → views) with `--max-files` (default **40** — raise it for larger corpora, the run truncates silently), `--output`, `--resume`. The interactive report and encoded dataset go to the OS temp dir (`%TEMP%/webminer-pereg/…`), not `--output` |
| `webminer views <result-dir>` | Rebuild interactive views from an existing clustering result |

Any other command is forwarded verbatim to `scent-miner.jar` (e.g. `webminer encode <dir>`). The same `~/.scent/webminer` installation is used by the [web-miner skill](../../skills/browser4-web-miner/SKILL.md).

### Plugins & MCP tools

| Command | Description |
|---|---|
| `plugin list` | List the installed plugin JARs (and their load/enabled status) — **not** the tools they expose |
| `plugin info <name>` | Show one installed plugin; the short name the CLI advertises (`captcha`, `browser4-captcha`, a JAR name or a path) resolves to the installed artifact, and a miss lists what is installed |
| `plugin install <file>` | Install a plugin from a local JAR (a shell-expanded glob or a literal `*` also works; when several JARs match, the one matching this CLI's version is installed and the choice is reported). Restart the backend afterwards |
| `plugin remove <name>` | Remove a plugin |
| `plugin <domain> <method>` | Run one plugin tool, e.g. `plugin media detectVideos` |
| `plugin <domain> --help` | The methods of one plugin domain (also `--help plugin-<domain>`) |
| `tool list [--filter <substr>]` | Every MCP tool name the backend advertises (or `GET /mcp/tools`) |
| `tool call <name> [--json '{…}']` | Invoke any advertised tool by name; `--fail-on-error` exits non-zero when the payload reports a failure (`success:false`, `isError:true`, a non-empty `error`, or a leading `PERMISSION_DENIED` refusal — the backend flags a policy refusal in the envelope, and an older backend's text-only refusal is recognized too) |

A development runtime bundle ships the first-party plugins the checkout builds (`swarm`, `images`,
`markdown`, `media`, `seo`); `captcha`, `pptx`, `profile-import` and `summary-demo` are installed on
demand. See `skills/browser4-cli/references/plugins.md` for the full story.

### Install / Admin

| Command | Description |
|---|---|
| `install` | Install the self-contained Browser4 runtime bundle |
| `upgrade` | Upgrade Browser4 to the latest version (or a specified release tag) |
| `uninstall` | Remove all globally installed browser4-cli and its runtime data |

### Config

| Command | Description |
|---|---|
| `config` | List all CLI configuration values (server, timeout, proxy, session, extension_id) |
| `config get <key>` | Get a single configuration value |
| `config set <key> <value>` | Set a configuration value (persisted to `~/.browser4/config.json`) |
| `config delete <key>` | Remove a configuration value, resetting it to default |

Keys: `server` (default Browser4 URL), `timeout` (seconds, positive integer), `proxy` (download proxy URL), `session` (default session name), `extension_id` (id of a locally loaded Browser4 extension, used by `attach --extension`). Configuration values are global fallbacks — explicit flags (`--server`, `--timeout`, `--proxy`, `-s`) override them per invocation, and `BROWSER4_EXTENSION_ID` overrides the persisted `extension_id`.

### Global options

| Option | Description |
|---|---|
| `--help [command]` | Print help (all commands, or detailed help for a specific command) |
| `--help --examples` | Print both example sections: the command's bundled CLI examples (all of a page's `Examples:` groups, not just the first; every visible command ships one), then the MCP argument examples the backend publishes for the tool the command maps to — the latter are what `browser4-cli tool call <tool> --json` takes |
| `--version` | Print version |
| `--json` | Emit machine-parseable JSON to stdout |
| `-q, --quiet` | Suppress normal output, only show errors |
| `-s <name>` | Named session label |
| `--server <url>` | Override Browser4 server URL |

## Tool Selection Guide

See the [SKILL.md](skills/browser4-cli/SKILL.md) decision trees for the full reference. Quick summary:

### How to Extract Data

```
Need to extract data from a page?
├─ Interactive page (click, fill, scroll first)? → snapshot + refs, then extract
├─ Static page, one field? → htmlsnapshot get text "<selector>"
├─ Static page, multiple correlated fields? → htmlsnapshot query --sql @query.sql
├─ Several outputs from one page (text + links + images)?
│  → scrape --formats "markdown,links,images"   # one capture for all of them
├─ Natural language ("find the price")? → extract (needs LLM key)
└─ High volume, many pages? → crawl or swarm with --sql
```

### How to Process at Scale

```
Need to process multiple pages?
├─ Single list page? → htmlsnapshot query with LOAD_AND_SELECT
├─ List of known URLs? → crawl --seed-file urls.txt --depth 0 --sql @query.sql
├─ Need parallel execution? → swarm create → swarm query --seed-file ...
└─ Repeated monitoring? → loop -i 3600 -- eval "..."
```

### How to Turn HTML into Spreadsheets — Zero LLM Tokens

[WebMiner](https://github.com/platonai/web-miner) clusters downloaded HTML files into structured spreadsheets via ML — no API keys, no LLM Tokens. Free tier (SMILE engine) handles < 1,000 pages; commercial tier (Apache Spark ML) scales to 100K+ pages/day.

```
browser4-cli webminer install
browser4-cli webminer all ./html-pages/
# → Interactive HTML report + Excel spreadsheets
```

Requires JDK 17+ (auto-detected). See `browser4-cli help webminer` and [web-miner](https://github.com/platonai/web-miner).

## Build

```bash
cargo build --release
# Binary: target/release/browser4-cli
cargo install --path .
```

## Architecture

| Module | Purpose |
|---|---|
| `src/main.rs` | Entry point, command dispatch, session lifecycle |
| `src/commands.rs` | Command definitions (name, args, options, MCP tool mapping) |
| `src/args.rs` | CLI argument parsing |
| `src/http.rs` | HTTP client for `/mcp/call-tool` |
| `src/state.rs` | Persistent CLI state (`~/.browser4/cli-state.json`) and runtime data directory resolution |
| `src/daemon.rs` | Local Browser4 server auto-start (Maven / jar / download) |
| `src/managed_processes.rs` | Server process registry and force-cleanup |
| `src/snapshot.rs` | Snapshot & screenshot file helpers |
| `src/help.rs` | Help text generation |

## Testing

### Filtering by target

`browser4-cli` has 3 test targets, defined in `Cargo.toml`:

| Command | Target |
|------|-------------|
| `cargo test` | All 3 targets |
| `cargo test --lib` | Only `#[cfg(test)] mod tests` in `src/lib.rs` |
| `cargo test --bin browser4-cli` | Only `#[cfg(test)]` blocks in `src/main.rs` and other `src/*.rs` files |
| `cargo test --test e2e` | Only `tests/e2e/mod.rs` (uses a custom harness) |

`--lib` and `--bin` can be combined:
```bash
# Run all unit tests (lib + bin), skip e2e
cargo test --lib --bin browser4-cli

# Run e2e tests separately (slower, requires a running backend)
cargo test --test e2e -- --nocapture
```

> [!TIP]
> `cargo test` runs all 3 targets by default.  Use `--lib --bin browser4-cli`
> during development to stay in the fast feedback loop.  Reach for
> `--test e2e` only when you specifically need integration coverage.

### Filtering by test name / module

```bash
# Exact match on function name
cargo test test_mousewheel_params_preserve_decimal_numbers

# Substring match — any test whose name contains "mousewheel"
cargo test mousewheel

# Filter by module path prefix
cargo test daemon::tests

# Module + function
cargo test daemon::tests::test_find_browser4_root

# Multiple patterns (OR semantics)
cargo test mousewheel keypress
```

### Filtering by test attribute

```bash
# Run only tests marked with #[ignore]
cargo test -- --ignored

# Run both normal and ignored tests
cargo test -- --include-ignored
```

### Controlling output

```bash
# Show println! output (captured by default)
cargo test -- --nocapture

# Show full output even for passing tests
cargo test -- --show-output

# Limit concurrency
cargo test -- --test-threads 1
```

### e2e-specific

e2e uses a custom harness (`harness = false`). Arguments after `--` are forwarded to
`tests/e2e/mod.rs`'s `main()`:

```bash
# Basics
cargo test --test e2e -- --nocapture

# Run only "Extended" level scenarios (default is "Basic")
cargo test --test e2e -- --nocapture --level EXTENDED

# Limit to 1 scenario
cargo test --test e2e -- --nocapture --scenario-limit 1

# Run a specific scenario (exact match)
cargo test --test e2e -- --nocapture --scenario test_e2e_batch_form_submission

# Wildcard — match multiple scenarios
cargo test --test e2e -- --nocapture --scenario *open*
cargo test --test e2e -- --nocapture --scenario test_e2e_swarm_*

# Re-run scenarios that failed last time
cargo test --test e2e -- --nocapture --failed

# Fail on every failing scenario (default tolerates up to 5)
cargo test --test e2e -- --nocapture --max-failures 0

# Enable scenarios excluded by default (batch, install/upgrade, mock-LLM agent)
cargo test --test e2e -- --nocapture --enable-all

# Combine flags
cargo test --test e2e -- --nocapture --failed --enable-all

# List all available scenarios without running them
cargo test --test e2e -- --list

# More examples:
cargo test --test e2e -- --nocapture
cargo test --test e2e -- --nocapture --level Basic
cargo test --test e2e -- --nocapture --scenario-limit 1
cargo test --test e2e -- --nocapture --enable-all
cargo test --test e2e -- --nocapture --batch-only
cargo test --test e2e -- --nocapture --max-failures 0
cargo test --test e2e -- --nocapture --scenario *open*
cargo test --test e2e -- --nocapture --scenario test_e2e_batch_*
cargo test --test e2e -- --nocapture --scenario test_e2e_swarm_*
cargo test --test e2e -- --nocapture --scenario test_e2e_agent_*
cargo test --test e2e -- --nocapture --scenario test_e2e_agent_task_commands
cargo test --test e2e -- --nocapture --scenario-from test_e2e_mouse_and_dialog
cargo test --test e2e -- --nocapture --scenario-from test_e2e_navigation_and_storage --scenario-limit 5
cargo test --test e2e -- --nocapture --failed
cargo test --test e2e -- --nocapture --scenario test_e2e_eval_command --fail-fast
cargo test --test e2e -- --nocapture --force-remote-bundle

# Nightly regression testing (runs all scenarios, no failure tolerance)
cargo test --test e2e -- --nocapture --level All --enable-all --max-failures 0
```

### File-backed mock LLM scenarios (`agent run`)

The multi-step `agent run` e2e scenarios use a real Browser4 backend with
`FileBackedChatModel`: the test harness prepares numbered response files under
`BROWSER4_TEST_LLM_RESPONSE_DIR` and the backend reads those files instead of
calling a real LLM. The scenarios are excluded by default; pass `--enable-all`
to include them in a full run, or use an explicit `--scenario` filter:

```bash
# Run all four file-backed mock-LLM scenarios
cargo test --test e2e -- --nocapture --scenario test_e2e_agent_run_mock_llm_* --level EXTENDED

# Run a single scenario
cargo test --test e2e -- --nocapture --scenario test_e2e_agent_run_mock_llm_multi_step_cli_tools --level EXTENDED

# Include them in a full Extended run
cargo test --test e2e -- --nocapture --level EXTENDED --enable-all
```

Scenario names:

- `test_e2e_agent_run_mock_llm_multi_step_cli_tools`
- `test_e2e_agent_run_mock_llm_task_complete_protocol`
- `test_e2e_agent_run_mock_llm_async_then_result`
- `test_e2e_agent_run_mock_llm_failure_then_recovery`

The first mock-LLM scenario restarts the backend with the mock configuration;
later scenarios reuse that backend. Before executing, the harness asks the
backend's `/api/doctor/llm-status` endpoint whether `detectedVia` is
`test_file_backed`. If the backend does not support the file-backed mock LLM,
the scenario prints `SKIPPED` and continues with the rest of the suite instead
of failing.

### Process sweep scope (several checkouts on one machine)

Before the first scenario and after the last one, the harness sweeps orphaned
Browser4 processes. That sweep is **scoped to the checkout it runs from**: it
stops only backends this checkout launched (recognised by the checkout root in
the backend JVM's command line — the bundled JRE, the classpath, or
`-Dbrowser4.agent.workspace`), the backends this workspace registered, and the
browsers those backends started. A neighbouring checkout's backend — and any
agent task it is running — is left alone, which is what makes several checkouts
(running `cargo test --test e2e` in one while an agent works in another) safe on
one machine.

Each killed pid is logged as a `[sweep] kill pid=… source=… cmd=…` line, so a
sweep can be audited after the fact.

To get the old machine-wide sweep (every Browser4 backend and browser on the
machine, the behaviour before issue #640):

```bash
BROWSER4_SWEEP_ALL_WORKSPACES=1 cargo test --test e2e -- --nocapture
```

## License

Apache-2.0
