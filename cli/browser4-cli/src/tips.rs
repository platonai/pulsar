//! CLI tip system — shows a relevant, rotating tip on stderr after each
//! successful command to remind AI agents of advanced Browser4 capabilities.
//!
//! Tips are **suppressed by default**.  They are only shown when the user
//! passes the `--show-tip` / `-tip` global flag.
//!
//! Tips are additionally suppressed when `--json` or `--quiet` is active,
//! and for infrastructure commands (help, version, install, etc.).
//!
//! The rotation cursor is persisted in the CLI state dir, so the same command
//! walks through its tips across separate invocations instead of repeating the
//! first one.

use std::path::Path;

// ---------------------------------------------------------------------------
// Tip data
// ---------------------------------------------------------------------------

struct Tip {
    /// The tip text (must be a single line for clean stderr output).
    text: &'static str,
}

// ---------------------------------------------------------------------------
// Command-specific tips
// ---------------------------------------------------------------------------

const TIPS_SNAPSHOT: &[Tip] = &[
    Tip {
        text: "Use `snapshot --auto-diff` after interactions to capture and diff against the previous snapshot — the appendix lists the added/removed elements with their refs",
    },
    Tip {
        text: "Use `snapshot -v 0` for the current visible screen — avoids large snapshots exceeding context limits",
    },
    Tip {
        text: "Use `snapshot grep <pattern>` to search the page's accessibility tree without reading a snapshot file",
    },
    Tip {
        text: "Use `snapshot -i` to merge inner text into element names so ref lines read as self-contained targets (not a strict filter — pair with `-v 0` to bound the output size)",
    },
    Tip {
        text: "Use `snapshot --stdout --page 1` to read snapshots directly in stdout without file access",
    },
    Tip {
        text: "Use `snapshot --filename result.yaml` for named output — great for workflow artifact tracking",
    },
];

const TIPS_HTMLSNAPSHOT_GET: &[Tip] = &[
    Tip {
        text: "Reads capture the active page first and then serve that snapshot, so `htmlsnapshot get` / `query` / `export` always see what the tab shows right now (form results, SPA updates, `eval` mutations) — no capture needed first",
    },
    Tip {
        text: "Add `--expires 1d` (also `-expires 1d`) to a read to serve the snapshot already in the store while it is younger than a day, leaving the tab untouched — the way to work on the previous snapshot version. `--expires 0s` (the default) means the live page, and is the explicit spelling of what `-refresh` used to say",
    },
    Tip {
        text: "Use PowerCSS `:expr()` selectors: `htmlsnapshot get all attr \"img:expr(width>400)\" src` to get large images only",
    },
    Tip {
        text: "Use `htmlsnapshot get all` (note the `all` keyword) to extract ALL matching elements, not just the first",
    },
    Tip {
        text: "To correlate multiple fields (titles + prices + URLs) from a list page, use `htmlsnapshot query` with X-SQL — `get all` arrays can't be aligned across independent calls. See skills/browser4-cli/references/x-sql-dom-load-select.md",
    },
    Tip {
        text: "Use `htmlsnapshot inspect <selector>` to analyze DOM structure and discover CSS selectors before extracting",
    },
    Tip {
        text: "Use `get attr <ref> id` or `get attr <ref> class` to bridge a snapshot ref to a CSS selector",
    },
    Tip {
        text: "Use `--page N --page-size 500` for paginated results when extracting many elements",
    },
    Tip {
        text: "Use `htmlsnapshot export --clean` to strip scripts, styles, and non-standard attributes — produces minimal HTML ideal for LLM consumption",
    },
];

const TIPS_READABILITY: &[Tip] = &[
    Tip {
        text: "Use `htmlsnapshot readability` to extract the main article in one step — no CSS selectors, no LLM tokens. Deterministic Readability-style heuristic on a fresh snapshot of the active page (the tab is captured first)",
    },
    Tip {
        text: "`htmlsnapshot readability <url>` reads that URL's own stored copy (fetched read-only when the store has nothing) — it never files the current tab's document under the URL you pass",
    },
];

const TIPS_HTMLSNAPSHOT_QUERY: &[Tip] = &[
    Tip {
        text: "X-SQL has ~200 functions across DOM_*, STR_*, and ARRAY_* namespaces — see skills/browser4-cli/references/x-sql.md",
    },
    Tip {
        text: "Use `STR_DEFAULT_IF_BLANK(value, 'N/A')` to handle missing values gracefully in X-SQL results",
    },
    Tip {
        text: "X-SQL supports `ORDER BY`, `WHERE`, `LIMIT` — full SQL power directly on DOM data",
    },
    Tip {
        text: "Use `DOM_LOAD_AND_SELECT(url, css, offset, limit)` with pagination params to handle large result sets",
    },
    Tip {
        text: "Use `:expr()` pseudo-selectors in X-SQL CSS queries to filter by size, position, and content density",
    },
    Tip {
        text: "`htmlsnapshot query --expires 1d` runs the query over the snapshot already in the store (younger than a day) instead of capturing the tab — deterministic re-runs over one fixed page version",
    },
];

const TIPS_INTERACTION: &[Tip] = &[
    Tip {
        text: "Refs are single-use! Always re-snapshot after any interaction before using refs again",
    },
    Tip {
        text: "Use `snapshot --auto-diff` after this interaction to verify the page changed as expected",
    },
    Tip {
        text: "Use `fill` instead of `click` + `type` — it replaces the field content (React-controlled inputs and contenteditable composers included), avoiding appended text; a write the page drops fails loudly",
    },
    Tip {
        text: "If 'fill' fails with 'not focusable', try 'click <ref>' first then 'type <text>' — some elements need a click to gain focus",
    },
    Tip {
        text: "Use `press Enter` after `fill` to submit forms — `fill` alone does not trigger submission",
    },
    Tip {
        text: "Use `generate locator <ref>` to get a robust CSS selector from a snapshot ref for repeated use",
    },
];

const TIPS_NAVIGATION: &[Tip] = &[
    Tip {
        text: "After navigation, capture with `snapshot -v 0` to get the current viewport with element refs",
    },
    Tip {
        text: "Use load options in the URL: `goto \"url -expires 1d -refresh\"` for caching control",
    },
    Tip {
        text: "Browsers open headless by default. Use `--headed` to see the browser window for debugging",
    },
    Tip {
        text: "`-s <name>` is a GLOBAL flag — place it BEFORE the command: `browser4-cli -s job-42 goto <url>`; after the command it is rejected as a positional argument",
    },
    Tip {
        text: "`goto` returns as soon as the page stops changing (capped by `browser.navigation.settle.ms`, env `BROWSER4_NAVIGATION_SETTLE_MS`, 0 disables) — if the content still arrives late, follow with `wait \"<css>\"`",
    },
];

const TIPS_EVAL: &[Tip] = &[
    Tip {
        text: "Use `eval --file script.js` or `eval --stdin` to avoid shell quoting pain on Windows",
    },
    Tip {
        text: "Use `eval --json` for machine-parseable JSON output — perfect for piping to other tools",
    },
    Tip {
        text: "Use `eval --await` for async JavaScript (fetch, setTimeout, etc.) — waits for the Promise to resolve",
    },
    Tip {
        text: "For structured data extraction without quoting pain, consider X-SQL: `htmlsnapshot query --sql \"...\"`",
    },
    Tip {
        text: "Use `eval` with a `[ref]` argument to scope JS execution to a specific element: the expression MUST be an arrow function, e.g. `eval \"element => element.textContent\" e5`",
    },
    Tip {
        text: "When using `eval --ref`, write `element => element.property` — the element DOM node is passed as the first argument to your arrow function",
    },
    Tip {
        text: "Use `eval --wait-selector <css>` to wait for async-rendered content (React/SPA) before querying the DOM",
    },
    Tip {
        text: "If `eval` returns empty while `htmlsnapshot` finds elements, the page likely loads content asynchronously — wait for it (`wait \"<css>\"`) and re-run the read; every `htmlsnapshot` read captures the active page itself, so it sees the newly rendered content",
    },
];

const TIPS_AI_EXTRACTION: &[Tip] = &[
    Tip {
        text: "Use `--schema` with `extract` for structured JSON output matching your schema definition",
    },
    Tip {
        text: "For high-volume extraction, X-SQL is faster, cheaper, and more predictable than LLM-based extraction",
    },
    Tip {
        text: "Use `summarize --selector <css>` to focus AI summarization on a specific page section",
    },
];

const TIPS_SCROLL: &[Tip] = &[
    Tip {
        text: "After scrolling, wait for the newly loaded items (`wait <selector>`) — `wait --load networkidle` only proves the network went quiet",
    },
    Tip {
        text: "Use `scroll down <px>` with incremental values (e.g. 300px) to trigger lazy-loading without overshooting",
    },
];

const TIPS_WAIT: &[Tip] = &[
    Tip {
        text: "`wait --load networkidle` only proves the network went quiet — for results rendered by page JS, poll the result element: `wait <result-selector>`",
    },
    Tip {
        text: "Chain wait conditions: `wait <result-selector> && wait --load networkidle` for dynamic content that loads after interaction",
    },
    Tip {
        text: "Use `wait --fn \"document.readyState === 'complete'\"` for custom page-ready checks",
    },
    Tip {
        text: "Use `wait --url \"<glob>\"` to wait for SPA route changes after clicking navigation links",
    },
];

const TIPS_SCREENSHOT: &[Tip] = &[
    Tip {
        text: "Use `screenshot [ref]` to capture a specific element — much smaller than full-page captures",
    },
    Tip {
        text: "Use `--filename result.png` for workflow-friendly named output files",
    },
    Tip {
        text: "Combine with `pdf` command for document-ready page captures",
    },
];

const TIPS_NETWORK: &[Tip] = &[
    Tip {
        text: "Use `network requests --status 4xx,5xx` to surface failed API calls after an interaction",
    },
    Tip {
        text: "Use `network request <id>` to inspect the full request/response headers and body of a single request",
    },
    Tip {
        text: "Record a session with `network har start --content text`, then `network har stop ./capture.har` and import it in Chrome DevTools (Network → import)",
    },
    Tip {
        text: "Use `network requests --clear` before an interaction to watch only the requests it triggers",
    },
    Tip {
        text: "Mock API responses with `network route \"**/api/*\" --body '{\"ok\":true}' --content-type application/json`, and restore with `network unroute`",
    },
    Tip {
        text: "Block noisy requests (ads, analytics) with `network route \"**/analytics*\" --abort --resource-type xhr,fetch`",
    },
];

const TIPS_CRAWL: &[Tip] = &[
    Tip {
        text: "Use `--seed-file urls.txt --depth 0` for bulk fetching known URLs without link discovery",
    },
    Tip {
        text: "Use `--sql` (or `--sql @query.sql`) with crawl to extract structured data from every crawled page. Use @url as the page URL placeholder",
    },
    Tip {
        text: "Use `--format csv -o results.csv` with `--sql` to save extracted crawl data directly to a spreadsheet-ready file",
    },
    Tip {
        text: "`--session <name>` (or `-s <name>`) pins the browser profile the pages are read with: warm a session's locale / delivery location once (`open -s shop <url>`), then crawl with it. Cookies decide what the site answers",
    },
    Tip {
        text: "Use `--out-link-pattern <regex>` to filter which links to follow during crawling — it matches anywhere in the URL (`product/`, not `/product/`)",
    },
    Tip {
        text: "Combine `crawl` with `swarm`: crawl discovers URLs, swarm scrapes them in parallel",
    },
    Tip {
        text: "Use `--depth 1` for single-level crawling — discover links from one page only",
    },
    Tip {
        text: "Use `--parallel 8` to collect up to 8 pages at once, each on its own browser tab; the crawl reports the peak overlap it actually achieved",
    },
    Tip {
        text: "Use `--parallel 1` when a site rate-limits you — it restores the strictly sequential crawl",
    },
    Tip {
        text: "A crawl interrupted by a restart, a crash or `--timeout` keeps a checkpoint: `crawl list --status interrupted`, then `crawl resume <task-id>` continues it without re-requesting URLs that already succeeded",
    },
    Tip {
        text: "`crawl resume <task-id> --retry-failed` re-fetches the URLs that failed terminally; plain `crawl resume` leaves them failed",
    },
];

const TIPS_SWARM: &[Tip] = &[
    Tip {
        text: "Use `--max-browser-contexts 3` to control parallelism in swarm operations",
    },
    Tip {
        text: "Use `--seed-file urls.txt` with `swarm submit` for bulk URL processing",
    },
    Tip {
        text: "Use `swarm query` with X-SQL to run the same structured extraction across all swarm results",
    },
    Tip {
        text: "Every `swarm submit` gets a batch id — check that submission later with `swarm list --batch <id>` (add `--status failed` for just the failures)",
    },
    Tip {
        text: "`swarm create --session <name>` reads the site with that session's warmed profile (locale, currency, delivery location); it forces one browser context, because a Chrome user-data directory cannot be shared",
    },
    Tip {
        text: "Use `--display-mode HEADLESS` for swarm operations to reduce resource usage",
    },
];

const TIPS_AGENT: &[Tip] = &[
    Tip {
        text: "Use `extract` or X-SQL for data extraction instead of `agent run` — faster and more predictable",
    },
    Tip {
        text: "Use `agent status` and `agent result` to poll async agent tasks",
    },
    Tip {
        text: "A running agent can park on you: `agent status <id>` prints one `waiting for you` line for its question (`pendingQuestion`) and pending approvals; answer with `agent answer <id> --question-id <qid> \"<text>\"` (in `agent run -i`, `/answer <text>`) and approve with `/approve <request-id>`",
    },
    Tip {
        text: "Use `agent run --wait --wait-timeout <seconds>` to block for a result — long browsing tasks may need more than the 600s default",
    },
    Tip {
        text: "`agent run` tasks keep a progressive memory — repeated tasks reuse past selectors and blockers (see the `## Memory` section in the task prompt)",
    },
    Tip {
        text: "Task type is browser by default — pass `agent run --coding` to explicitly mark a pure coding task (file/build work, no browser page)",
    },
    Tip {
        text: "`agent run \"<task>\" --follow` streams every tool call and the model's own text; Ctrl+C cancels the task instead of orphaning it",
    },
    Tip {
        text: "`agent run <task> --access read-build` lets a coding task read the workspace and run the build, but not edit files or use the shell — `--access write` allows edits while keeping the shell off",
    },
    Tip {
        text: "A step refused by `--access` is not a dead end: the agent calls `coding.requestAccess(effect, target)`, gets a pending requestId back immediately and keeps working; approve it via `POST api/agent/<taskId>/access/<requestId>/approve`. `denyTools`, protected paths and the workspace boundary are never approved away",
    },
    Tip {
        text: "Reads are wider than writes: a task can read Browser4's own folders (the data root `~/.browser4` — logs, task data, tmp — the source checkout, and any `-Dbrowser4.agent.readPaths=<dirs>` folder) but cannot write them; OS credential stores such as `~/.ssh` stay refused. `coding.permissions` lists the roots",
    },
    Tip {
        text: "A run without a TTY cannot be watched, so it starts from `full` (network on) instead of the server-wide preset — `browser4.agent.access.unattended` (`deny`/`read`/`read-build`/`write`/`full`) overrides that; a watched `-i` session on a TTY keeps `browser4.agent.access`",
    },
    Tip {
        text: "`agent run -i` keeps a session open — type a line while a task runs to steer it, /status and /cancel to inspect or stop it, /stats for the run's LLM rounds, token usage and tool calls, /tasks to list the session's task ids and /result <task-id> [--json] [--full] to re-print one as sections (--json: pretty envelope, --full: nothing folded); the prompt itself says what the next line does (`agent>` task, `steer>` steering, `steer[N]>` queued, `steer!>` an access request waiting for /approve)",
    },
    Tip {
        text: "After every task `-i` predicts 2-3 next steps as numbered TASKS — the model's own `nextSuggestions` first, then the files/problems it left behind — so type the number instead of reconstructing the next task",
    },
    Tip {
        text: "Tasks of one `-i` session are not independent: each new task inherits the ACTUAL conversation of the earlier ones (model messages, tool calls and results, your steering lines, each task's outcome with its files and workspace) as a `## Session context` block — over `browser4.agent.session.contextTokens` (24000 by default) the model compacts it with a compression instruction that keeps the goal, corrections, files and open problems, and the conversation is persisted per session so a backend restart keeps it; `/new` starts a deliberately fresh context",
    },
    Tip {
        text: "`agent run -i` without `-s` gets its own `interactive-<hash>` session (printed in the banner, reusable as `-s`), so two interactive sessions never share the backend DEFAULT pool — their context and their queued tasks stay separate. A later process resumes it with `agent run -i --continue` (the id is recorded in the CLI state dir, and the backend keeps the conversation for 12h by default)",
    },
    Tip {
        text: "A steering line typed just before a task ends can no longer reach the model: `-i` prints `⚠ steering not delivered — the task ended first` and appends the line to the next task's inherited context",
    },
    Tip {
        text: "Every task runs in its own workspace — artifacts of an earlier run never show up in this run's `filesChanged`. `--resume <id>` reuses the interrupted task's workspace; `--shared-workspace` opts into the old shared directory",
    },
    Tip {
        text: "`agent run <task> --workspace <dir>` works IN PLACE in a folder you name (it must already exist): nothing is copied, merged, archived or swept, so a `--coding` run there edits the directory directly — the backend's own checkout is refused, because that would bypass the isolated worktree and its verify-gated merge",
    },
    Tip {
        text: "`agent run -i` prints a web console URL (`…/agent.html?session=<id>`): its sidebar lists every session this backend remembers, grouped by the workspace its tasks used (`--workspace`, otherwise 临时工作区), and clicking a session switches the page to it and restores its context",
    },
    Tip {
        text: "`agent run <task> --token-budget <n>` caps THIS task only (0 = unlimited); `config set agent.token.budget.total` changes every later run on the backend",
    },
    Tip {
        text: "`agent run <task> --add-dir <folder>` lets the task read, write and execute in a folder besides its workspace (repeat the flag for more); the folder must exist on the backend machine, credential stores stay refused, and `--access` still decides whether it is read-only. In `agent run -i`, `/add-dir <folder>` grants one mid-session and `/dirs [clear]` lists or drops the grants",
    },
    Tip {
        text: "`agent run <task> --unrestricted` runs the task with YOUR OS permissions — full preset, no workspace/protected rails, no OS sandbox — and the shell's command allow-list is off too, so inline scripts and PowerShell cmdlets run as written (shapes the checker cannot decompose, such as `for` loops and blocks, are handed to the platform shell in every mode). It is audited and inherited by `--resume`; OS credential stores (`~/.ssh`, `~/.aws`, …) and commands that would kill or rebuild the backend stay refused",
    },
    Tip {
        text: "`agent result <id>` exits non-zero for a failed task — read `errorCode` and the `resume:` line, or pass `--allow-failed` to exit 0 while still seeing the failed payload",
    },
    Tip {
        text: "Ctrl+C asks the backend to cancel the task in every wait mode (`-i`, `--follow`, `--wait`) — the run lives on the server, so interrupt it instead of killing the CLI; a force-killed CLI leaves the task running and `agent status <id>` is how you find it again",
    },
];

const TIPS_WEBMINER: &[Tip] = &[
    Tip {
        text: "webminer clusters downloaded HTML pages into interactive views — start with `webminer install`, then `webminer run example`",
    },
    Tip {
        text: "Use `webminer all <html-dir>` to run the full pipeline (encode → cluster → views) with cluster counts auto-detected",
    },
    Tip {
        text: "Export pages to HTML first (e.g. `htmlsnapshot export`) — webminer works offline on local HTML files",
    },
    Tip {
        text: "Rebuild views next to your clustered results with `webminer views <html-dir>-ml-output/kmeans-result/p<timestamp>`",
    },
];

const TIPS_ATTACH: &[Tip] = &[
    Tip {
        text: "Before any attach/open/goto, run `browser4-cli discover` once — it prints every CDP browser (with profile + auth tier + the CLI session already bound to each port), every managed session, and a recommendation that tells you whether attach --extension would be hijacking the user's daily browser for zero benefit. Re-attach a bound session by name (`-s <name> attach --cdp <port>`) instead of creating a second one for the same browser",
    },
    Tip {
        text: "Use `attach --extension edge` (or chrome) to drive the browser you already have open — no CDP port, no second browser",
    },
    Tip {
        text: "Use `attach --extension chrome` to reuse the Chrome you already have open, with all your logins — no CDP port, no second profile",
    },
    Tip {
        text: "`attach --cdp chrome` needs a browser started with `--remote-debugging-port` and its own `--user-data-dir`; Chrome refuses a debug port on the default profile",
    },
    Tip {
        text: "Use `attach --cdp msedge` to connect to Microsoft Edge via CDP",
    },
    Tip {
        text: "`attach --cdp ego-lite` drives Citro Labs ego lite: start it with `ego --remote-debugging-port=9222` (its normal profile accepts one) — ego-lite is CDP only, and its port is resolved from ego lite's own processes",
    },
    Tip {
        text: "`attach` prints the session tab it drives, and `disconnect` names the tab it released",
    },
    Tip {
        text: "A reachable CDP endpoint with no page target is refused (`ENDPOINT_NO_PAGE_TARGETS`); rerun the same attach with `--create-tab` to let Browser4 open exactly one blank tab there and continue",
    },
];

const TIPS_COOKIE: &[Tip] = &[
    Tip {
        text: "Use `state save` and `state load` to persist/restore cookies and localStorage across sessions",
    },
    Tip {
        text: "Use `cookie list` to inspect all cookies set by the current page",
    },
];

const TIPS_SELECT: &[Tip] = &[
    Tip {
        text: "Use `select <ref> \"<value>\"` for dropdowns — value matches option text or value attribute",
    },
    Tip {
        text: "Use `--verify` with `select` to confirm the selected value actually changed",
    },
];

const TIPS_INSPECT: &[Tip] = &[
    Tip {
        text: "Use `htmlsnapshot inspect [selector] --max 20` to analyze DOM patterns across multiple elements",
    },
    Tip {
        text: "Use `htmlsnapshot inspect` without arguments to get a structural overview of the entire page",
    },
    Tip {
        text: "After inspect, use `htmlsnapshot get attr \"img[src]\" src` to extract image URLs, or `\"a[href]\" href` for links",
    },
    Tip {
        text: "Use `:expr(width > 200 && height > 200)` in selectors to filter elements by size — perfect for finding large hero images",
    },
];

const TIPS_TABS: &[Tip] = &[
    Tip {
        text: "Use `tab select <index>` or `tab select --guid <guid>` to switch between tabs — then re-snapshot to get fresh refs for the new tab",
    },
    Tip {
        text: "Use `tab new [url]` to open a page in a new tab without losing the current page state",
    },
    Tip {
        text: "Use `tab close [index]` or `tab close --guid <guid>` to close a tab by its index or stable GUID from tab list output",
    },
    Tip {
        text: "Use `tab list` to see all tabs with their index, GUID, title, and URL — the GUID is stable even when tabs are reordered",
    },
];

const TIPS_FRAME: &[Tip] = &[
    Tip {
        text: "Use `frame <iframe-selector>` to switch into an iframe — click/fill/type/isVisible then resolve inside it (e.g. `frame \"#pay-frame\"` then `fill \"#card-number\" ...`)",
    },
    Tip {
        text: "Use `frames` to list the page frame tree (names + URLs) and find the frame you need to switch into",
    },
    Tip {
        text: "After `frame`, use `frame main` to return to the main document — navigation (goto/open) resets the frame scope automatically",
    },
    Tip {
        text: "`frame` also accepts a frame name, frame id, or URL fragment from `frames` output — not just CSS selectors",
    },
];

const TIPS_STORAGE: &[Tip] = &[
    Tip {
        text: "Use `localstorage get` and `sessionstorage get` to extract client-side stored data",
    },
    Tip {
        text: "Use `state save` before and `state load` after to checkpoint browser state across sessions",
    },
];

const TIPS_HTMLSNAPSHOT_GREP: &[Tip] = &[
    Tip {
        text: "Use `htmlsnapshot grep -i <pattern>` for case-insensitive search across the DOM HTML",
    },
    Tip {
        text: "Use `htmlsnapshot grep -C 3 <pattern>` for context lines around matches",
    },
    Tip {
        text: "Use `htmlsnapshot grep --selector main <pattern>` to search within the first matching CSS element (querySelector). Use --selector-all to search across ALL matching elements (querySelectorAll).",
    },
    Tip {
        text: "Use `htmlsnapshot grep --selector-all \".product-card\" <pattern>` to search within every matching element, each annotated with its index",
    },
    Tip {
        text: "Add `--expires 1d` to grep inside the snapshot already in the store instead of the live page — the tab is not captured, so the search runs over the previous snapshot version",
    },
];

// ---------------------------------------------------------------------------
// General tips (shown after commands without specific tips, or mixed in)
// ---------------------------------------------------------------------------

const TIPS_GENERAL: &[Tip] = &[
    Tip {
        text: "Isolate tasks with named sessions — `-s <name>` is a GLOBAL flag, so write it BEFORE the command: `browser4-cli -s job-42 snapshot`",
    },
    Tip {
        text: "Multi-step workflows belong in a script — write the steps to a file and run it; state is shared through the session, not the process",
    },
    Tip {
        text: "Use `loop --times 10 --interval 5s <command>` for repeated task execution with pacing",
    },
    Tip {
        text: "Use `htmlsnapshot query --sql` (X-SQL) for structured data extraction — no JavaScript quoting pain",
    },
    Tip {
        text: "Combine `snapshot -v 0`, `htmlsnapshot get`, and `eval --json` for a complete extraction pipeline",
    },
    Tip {
        text: "Use `--server <url>` to target a remote Browser4 server for distributed scraping",
    },
    Tip {
        text: "Use `list` to see all active sessions and their current page URLs at a glance — add `--all` to include the sessions persisted by other checkouts (Workspace column)",
    },
    Tip {
        text: "Use `doctor` to diagnose Chrome, Java, and network issues when things aren't working",
    },
    Tip {
        text: "Use `star` to star the Browser4 repository as yourself — it goes through your signed-in GitHub CLI (`gh`) after one confirmation (`--gh` skips the prompt), or opens the page in the browser you are already logged into",
    },
    Tip {
        text: "Set BROWSER4_CLI_STATE_DIR to a writable path in sandboxed environments — reads and writes resolve the same directory (anchored at <workspace>/.b4scratch/cli-state, or ./.browser4-cli-state outside a workspace, when ~/.browser4 is not writable), and an agent sandbox injects it",
    },
];

// ---------------------------------------------------------------------------
// Cursor for tip rotation (persisted in the CLI state dir)
// ---------------------------------------------------------------------------

/// File under the CLI state dir that remembers which tip a command shows next.
///
/// The rotation used to live in a thread-local counter, but every CLI run is a
/// fresh process, so `--show-tip` replayed the first tip of each command forever.
const TIP_CURSOR_FILE: &str = "tips-cursor";

/// Pick the tip to show out of `len`, advancing the persisted cursor so
/// consecutive invocations walk the list.
///
/// A missing or unparsable cursor restarts at the first tip; a failed write only
/// costs the rotation, never the command.
fn next_tip_index(state_dir: &Path, len: usize) -> usize {
    let path = state_dir.join(TIP_CURSOR_FILE);
    let cursor = std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let _ = std::fs::create_dir_all(state_dir);
    let _ = std::fs::write(path, cursor.wrapping_add(1).to_string());
    (cursor % len as u64) as usize
}

// ---------------------------------------------------------------------------
// Map command name to its tip set
// ---------------------------------------------------------------------------

const TIPS_SCRAPE: &[Tip] = &[
    Tip {
        text: "One capture serves every format you ask for: `scrape --formats \"markdown,links,images\"` costs one page load, and because every field comes from that single capture they cannot disagree about what the page said",
    },
    Tip {
        text: "Run `scrape formats` to see what this build can deliver right now. A format it cannot deliver is left out of the document and named in `warning`, and `metadata.formatsDelivered` tells \"not requested\" apart from \"requested but unavailable\"",
    },
    Tip {
        text: "`scrape` takes no URL: every read targets the session's active page, so `open <url>` first is how you choose the page",
    },
    Tip {
        text: "`screenshot` and `pdf` produce files, not text — pass `--output <dir>` (or `-o`) and the CLI fetches them and prints the document with the local paths. Without it you only get the backend's own path",
    },
    Tip {
        text: "Quote a comma list: in PowerShell an unquoted `markdown,links` is three arguments and only the first reaches `--formats`",
    },
    Tip {
        text: "Pass `--strict` when a format this build cannot deliver should fail the command instead of being named in `warning` — without it the rest of the document still comes back",
    },
];

const TIPS_SCRAPE_FORMATS: &[Tip] = &[
    Tip {
        text: "`scrape formats` is the authority for this build: it lists every accepted id, whether it can be delivered, and why not",
    },
    Tip {
        text: "`scrape formats` takes no flags — the CLI adds `sessionId` to every call it makes",
    },
];

fn tips_for_command(command: &str) -> &'static [Tip] {
    match command {
        "snapshot" | "snapshot-grep" => TIPS_SNAPSHOT,
        "scrape" => TIPS_SCRAPE,
        "scrape-formats" => TIPS_SCRAPE_FORMATS,
        "htmlsnapshot" | "htmlsnapshot-export" => TIPS_HTMLSNAPSHOT_GET,
        "htmlsnapshot-get" => TIPS_HTMLSNAPSHOT_GET,
        "htmlsnapshot-query" => TIPS_HTMLSNAPSHOT_QUERY,
        "htmlsnapshot-grep" => TIPS_HTMLSNAPSHOT_GREP,
        "htmlsnapshot-inspect" => TIPS_INSPECT,
        "htmlsnapshot-summary" => TIPS_INSPECT,
        "htmlsnapshot-readability" => TIPS_READABILITY,
        "click" | "dblclick" | "hover" | "fill" | "type" | "press" | "check" | "uncheck"
        | "drag" | "keydown" | "keyup" => TIPS_INTERACTION,
        "goto" | "open" | "go-back" | "go-forward" | "reload" => TIPS_NAVIGATION,
        "eval" => TIPS_EVAL,
        "extract" | "summarize" => TIPS_AI_EXTRACTION,
        "scroll" | "scroll-to" => TIPS_SCROLL,
        "wait" => TIPS_WAIT,
        "screenshot" | "pdf" => TIPS_SCREENSHOT,
        "crawl" | "crawl-status" | "crawl-result" | "crawl-cancel" | "crawl-clear"
        | "crawl-list" | "crawl-resume" => TIPS_CRAWL,
        "swarm-create" | "swarm-submit" | "swarm-query" | "swarm-status" | "swarm-result"
        | "swarm-list" | "swarm-close" => TIPS_SWARM,
        "agent-run" | "agent-status" | "agent-result" | "agent-list" => TIPS_AGENT,
        "webminer" | "webminer-install" | "webminer-update" | "webminer-version"
        | "webminer-uninstall" | "webminer-run-example" | "webminer-all"
        | "webminer-views" => TIPS_WEBMINER,
        "attach" => TIPS_ATTACH,
        "network-requests" | "network-request" | "network-route" | "network-unroute"
        | "network-routes"
        | "har-start" | "har-stop" => TIPS_NETWORK,
        "cookie-list" | "cookie-get" | "cookie-set" | "cookie-delete" | "cookie-clear" => {
            TIPS_COOKIE
        }
        "select" => TIPS_SELECT,
        "tab-list" | "tab-new" | "tab-close" | "tab-select" => TIPS_TABS,
        "frame" | "frames" => TIPS_FRAME,
        "localstorage-list"
        | "localstorage-get"
        | "localstorage-set"
        | "localstorage-delete"
        | "localstorage-clear"
        | "sessionstorage-list"
        | "sessionstorage-get"
        | "sessionstorage-set"
        | "sessionstorage-delete"
        | "sessionstorage-clear" => TIPS_STORAGE,
        "state-save" | "state-load" => TIPS_STORAGE,
        "mousemove" | "mousedown" | "mouseup" | "mousewheel" => TIPS_INTERACTION,
        "get" => TIPS_HTMLSNAPSHOT_GET,
        "generate-locator" => TIPS_INTERACTION,
        _ => TIPS_GENERAL,
    }
}

/// Commands for which tips should never be shown (infrastructure / meta commands).
fn is_suppressed_command(command: &str) -> bool {
    matches!(
        command,
        "help"
            | "version"
            | "batch"
            | "loop"
            | "install"
            | "uninstall"
            | "upgrade"
            | "doctor"
            | "doctor-log"
            | "doctor-metrics"
            | "doctor-status"
            | "stop"
            | "status"
            | "kill-all"
            | "close-all"
            | "close"
            | "delete-data"
            | "list"
    )
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Show a relevant tip on stderr for the given command.
///
/// Tips are **suppressed by default**.  They are only shown when the user
/// explicitly passes the `--show-tip` / `-tip` global flag.
///
/// Additionally suppressed when:
/// - The command is an infrastructure/meta command
/// - `--json` output mode is active
/// - `--raw` / `--stdout` output mode is active
/// - `--quiet` mode is active
///
/// The function is a no-op in all of those cases.
pub fn show_tip(command: &str) {
    // Tips are suppressed by default — only show when --show-tip / -tip is active.
    if !crate::show_tip_active() {
        return;
    }

    // Suppress for infrastructure commands
    if is_suppressed_command(command) {
        return;
    }

    // Suppress in machine-readable output modes (--json, --raw, --stdout)
    // or quiet mode.  These checks must match the `quiet_active()` /
    // `json_active()` / `raw_active()` functions in main.rs.  We duplicate
    // the check here to keep the tips module self-contained.
    if crate::quiet_active() || crate::json_active() || crate::raw_active() {
        return;
    }

    let tips = tips_for_command(command);
    if tips.is_empty() {
        return;
    }

    // Rotate through the persisted cursor so separate invocations see different tips.
    let index = next_tip_index(&crate::state::resolve_default_state_dir(), tips.len());

    eprintln!("\n💡 Tip: {}", tips[index].text);
}

// ---------------------------------------------------------------------------
// Failure tips — actionable remediation for a rejected tool call
// ---------------------------------------------------------------------------
//
// The rotating tips above are discovery hints and stay opt-in (`--show-tip`).
// A failure tip is different: the call was rejected and the user has to act
// before anything else works, so it is shown whenever the command fails with a
// code the CLI can actually advise on — and never for a successful call.

/// Read the stable `[CODE]` token the backend writes into a failure message
/// (`ERROR: [RATE_LIMITED] …`).
///
/// Only SCREAMING_SNAKE_CASE is accepted, so brackets used for prose in an
/// ordinary message are not mistaken for a code.
fn error_code_from_message(message: &str) -> Option<&str> {
    let rest = message.get(message.find('[')? + 1..)?;
    let code = rest.get(..rest.find(']')?)?.trim();
    (!code.is_empty() && code.chars().all(|c| c.is_ascii_uppercase() || c == '_')).then_some(code)
}

/// True for the CLI's own request-timeout text ("… timed out …", or the
/// `deadline has elapsed` variant), which reaches the tip layer without a
/// backend error code attached.
fn is_client_side_timeout(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("timed out") || lower.contains("deadline has elapsed")
}

/// True for the driver's page-evaluate deadline
/// (`browser_evaluate failed: No response | Runtime.evaluate | #14, (PT30S)`).
///
/// A single `Runtime.evaluate` gets a fixed 30s CDP deadline that no `--timeout` or MCP
/// timeout can widen, so a page-side wait longer than that can only be polled from
/// outside (2026-10-29 Gate run: a 35s `eval --await` failed with `No response`).
fn is_evaluate_deadline(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    (lower.contains("runtime.evaluate") && lower.contains("no response")) || lower.contains("pt30s")
}

/// Parse the retry delay out of a rejection message
/// (`… ; retry after 45 ms`), for backends that report it in prose only.
fn parse_retry_after_ms(message: &str) -> Option<u64> {
    let lower = message.to_ascii_lowercase();
    let rest = lower.get(lower.find("retry after")? + "retry after".len()..)?;
    rest.trim_start()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()
}

/// The actionable tip for a failed command, or `None` when the failure has
/// none — a successful result, or a code the CLI cannot remedy (`INTERNAL`,
/// `INVALID_ARGUMENT`, …).
///
/// `error_code` / `retry_after_ms` are the structured fields the backend
/// attached to the rejected call (`http::ToolErrorMeta`); both are `None` when
/// the failure is only visible as text.
fn failure_tip_for(
    command: &str,
    error_message: &str,
    error_code: Option<&str>,
    retry_after_ms: Option<u64>,
) -> Option<String> {
    // A budget abort may arrive as prose only (an older payload without errorCode),
    // and it is actionable in a way no other failure is: two different knobs, easy to
    // confuse. Checked before the code extraction, which would otherwise drop it.
    if error_code == Some("TOKEN_BUDGET") || error_message.contains("Token budget exceeded") {
        let name = crate::help::public_command_name(command);
        return Some(format!(
            "Tip: '{name}' stopped at the run's cache-miss token budget (prompt-cache reads do not \
             count) — continue it with a bigger cap using \
             `agent run --resume <task-id> --token-budget <n>`, raise the cap for one task with \
             `agent run <task> --token-budget <n>`, or change the backend default with \
             `config set agent.token.budget.total <n>`."
        ));
    }
    // The page-evaluate deadline is worth naming before the code extraction: the
    // wrapped message carries `[INTERNAL]`, whose arm intentionally has no tip.
    if is_evaluate_deadline(error_message) {
        let name = crate::help::public_command_name(command);
        return Some(format!(
            "Tip: '{name}' hit the driver's 30s page-evaluate deadline — one evaluate cannot wait \
             longer and --timeout does not change it. Wait server-side instead: `wait <ms>`, \
             `wait --selector <css> --timeout <ms>`, or `wait --fn '<expr>' --timeout <ms>`; \
             or poll with short `eval` calls."
        ));
    }
    // The message is authoritative — the backend embeds the code in the text
    // (`ERROR: [RATE_LIMITED] …`); the structured field covers a response whose
    // text carries no token.
    let code = match error_code_from_message(error_message).or(error_code) {
        Some(code) => code,
        // The CLI's own request timeout carries no backend code, yet it is the
        // signature of a backend still busy with its first-use initialization.
        None if is_client_side_timeout(error_message) => "TIMEOUT",
        None => return None,
    };
    let name = crate::help::public_command_name(command);

    let tip = match code {
        "RATE_LIMITED" => {
            let wait = retry_after_ms
                .or_else(|| parse_retry_after_ms(error_message))
                .map(|ms| format!("retry after {ms} ms"))
                .unwrap_or_else(|| "retry after a short wait".to_string());
            format!("rate limit exceeded for '{name}' — {wait}, or lower batch concurrency.")
        }
        "SESSION_UNHEALTHY" => format!(
            "the session for '{name}' is unhealthy — re-open the session (the browser may have exited) and retry."
        ),
        "SESSION_NOT_FOUND" => format!(
            "no live session for '{name}' — open one first (e.g. `browser4-cli open <url>`)."
        ),
        // A client-side timeout is not proof the backend is down: the first
        // fetch-backed call after a backend start pays a multi-minute lazy
        // storage initialization, during which every tool call times out.
        "TIMEOUT" => format!(
            "'{name}' timed out — if the backend was just started, its first fetch-backed call can take \
             minutes while the page store initializes; retry once it warms up, or check `browser4-cli doctor log`."
        ),
        // A token-budget abort is handled before the code extraction (it may arrive as
        // prose only), so there is no arm for it here.
        // Everything else (INTERNAL, INVALID_ARGUMENT, …) has no CLI-side
        // remediation worth a line of noise.
        _ => return None,
    };

    Some(format!("Tip: {tip}"))
}

/// Print the actionable tip for a failed command, when there is one.
///
/// Unlike [show_tip] this is not opt-in — a rejection is remediation the user
/// needs now, not a rotating discovery hint.  It still respects the output-mode
/// suppressions (`--json`, `--quiet`, `--raw`/`--stdout`) and stays silent for
/// infrastructure commands.
pub fn show_failure_tip(
    command: &str,
    error_message: &str,
    error_code: Option<&str>,
    retry_after_ms: Option<u64>,
) {
    if crate::quiet_active() || crate::json_active() || crate::raw_active() {
        return;
    }
    if is_suppressed_command(command) {
        return;
    }
    if let Some(tip) = failure_tip_for(command, error_message, error_code, retry_after_ms) {
        eprintln!("{tip}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tips_for_known_commands() {
        // Snapshot
        assert!(!tips_for_command("snapshot").is_empty());
        // Navigation
        assert!(!tips_for_command("goto").is_empty());
        assert!(!tips_for_command("open").is_empty());
        // Interaction
        assert!(!tips_for_command("click").is_empty());
        assert!(!tips_for_command("fill").is_empty());
        assert!(!tips_for_command("type").is_empty());
        assert!(!tips_for_command("press").is_empty());
        // htmlsnapshot variants
        assert!(!tips_for_command("htmlsnapshot-get").is_empty());
        assert!(!tips_for_command("htmlsnapshot-query").is_empty());
        assert!(!tips_for_command("htmlsnapshot-grep").is_empty());
        assert!(!tips_for_command("htmlsnapshot-export").is_empty());
        assert!(!tips_for_command("htmlsnapshot-inspect").is_empty());
        assert!(!tips_for_command("htmlsnapshot-readability").is_empty());
        // Eval
        assert!(!tips_for_command("eval").is_empty());
        // Frame switching
        assert!(!tips_for_command("frame").is_empty());
        assert!(!tips_for_command("frames").is_empty());
        // AI
        assert!(!tips_for_command("extract").is_empty());
        assert!(!tips_for_command("summarize").is_empty());
        // Other
        assert!(!tips_for_command("screenshot").is_empty());
        assert!(!tips_for_command("crawl").is_empty());
        assert!(!tips_for_command("swarm-submit").is_empty());
        assert!(!tips_for_command("agent-run").is_empty());
        assert!(!tips_for_command("attach").is_empty());
        assert!(!tips_for_command("wait").is_empty());
        assert!(!tips_for_command("scroll").is_empty());
        assert!(!tips_for_command("select").is_empty());
        // General fallback
        assert!(!tips_for_command("some-unknown-command").is_empty());
    }

    #[test]
    fn test_scrape_has_its_own_tips_not_the_general_fallback() {
        // The fallback set is never empty, so `!is_empty()` proves nothing on its own.
        // These assertions name what the scrape tips must actually say.
        for command in ["scrape", "scrape-formats"] {
            let tips = tips_for_command(command);
            assert!(!tips.is_empty(), "{command}");
            assert!(
                tips.iter().any(|tip| tip.text.contains("scrape formats")),
                "{command} should point at the capability listing",
            );
        }

        // `--output` is the only way a binary format reaches the caller, so it has to be
        // discoverable from the tips rather than only from --help.
        assert!(
            tips_for_command("scrape")
                .iter()
                .any(|tip| tip.text.contains("--output")),
            "the scrape tips should mention --output",
        );
        // A suppressed command never shows tips at all, which would make the set dead
        // code that no test notices.
        assert!(!is_suppressed_command("scrape"));
        assert!(!is_suppressed_command("scrape-formats"));
    }

    #[test]
    fn test_tips_htmlsnapshot_get_includes_xsql_correlation_hint() {
        let has_xsql_tip = TIPS_HTMLSNAPSHOT_GET.iter().any(|t| {
            t.text.contains("correlate multiple fields")
                && t.text.contains("htmlsnapshot query")
                && t.text.contains("x-sql-dom-load-select.md")
        });
        assert!(
            has_xsql_tip,
            "TIPS_HTMLSNAPSHOT_GET should include a tip steering users to X-SQL for correlated multi-field extraction"
        );
    }

    #[test]
    fn test_suppressed_commands() {
        assert!(is_suppressed_command("help"));
        assert!(is_suppressed_command("version"));
        assert!(is_suppressed_command("batch"));
        assert!(is_suppressed_command("loop"));
        assert!(is_suppressed_command("install"));
        assert!(is_suppressed_command("uninstall"));
        assert!(is_suppressed_command("upgrade"));
        assert!(is_suppressed_command("doctor"));
        assert!(is_suppressed_command("stop"));
        assert!(is_suppressed_command("status"));
        assert!(is_suppressed_command("kill-all"));
        assert!(is_suppressed_command("close-all"));
        assert!(is_suppressed_command("list"));
        assert!(is_suppressed_command("close"));
        assert!(is_suppressed_command("delete-data"));
    }

    #[test]
    fn test_not_suppressed_commands() {
        assert!(!is_suppressed_command("goto"));
        assert!(!is_suppressed_command("click"));
        assert!(!is_suppressed_command("snapshot"));
        assert!(!is_suppressed_command("eval"));
        assert!(!is_suppressed_command("htmlsnapshot"));
        assert!(!is_suppressed_command("screenshot"));
    }

    // -----------------------------------------------------------------------
    // Failure tips
    // -----------------------------------------------------------------------

    /// The rejection text the private dispatcher sends: the code in brackets
    /// followed by the rate limiter's message, which repeats the delay.
    const RATE_LIMITED_MESSAGE: &str = "ERROR: [RATE_LIMITED] rate limit exceeded for browser_click \
         (limit 10); retry after 45 ms";

    #[test]
    fn test_error_code_from_message_reads_the_bracketed_code() {
        assert_eq!(error_code_from_message(RATE_LIMITED_MESSAGE), Some("RATE_LIMITED"));
        // The defensive path in http.rs strips the `ERROR: ` prefix but keeps
        // the code token.
        assert_eq!(
            error_code_from_message("[SESSION_NOT_FOUND] No active session"),
            Some("SESSION_NOT_FOUND")
        );
        assert_eq!(error_code_from_message("Clicked element e5"), None);
        assert_eq!(error_code_from_message("failed to parse [see docs]"), None);
    }

    #[test]
    fn test_parse_retry_after_ms() {
        assert_eq!(parse_retry_after_ms(RATE_LIMITED_MESSAGE), Some(45));
        assert_eq!(parse_retry_after_ms("retry after 1200 ms"), Some(1200));
        assert_eq!(parse_retry_after_ms("Retry After 7 ms"), Some(7));
        assert_eq!(parse_retry_after_ms("retry after a while"), None);
        assert_eq!(parse_retry_after_ms("Session not found"), None);
    }

    #[test]
    fn test_failure_tip_rate_limited_with_structured_retry_after() {
        let tip = failure_tip_for(
            "click",
            "ERROR: [RATE_LIMITED] rate limit exceeded for browser_click",
            Some("RATE_LIMITED"),
            Some(45),
        )
        .expect("a RATE_LIMITED failure must produce a tip");
        assert_eq!(
            tip,
            "Tip: rate limit exceeded for 'click' — retry after 45 ms, or lower batch concurrency."
        );
    }

    #[test]
    fn test_failure_tip_rate_limited_without_structured_retry_after() {
        // No structured field: the delay embedded in the message is used.
        let text_only = failure_tip_for("click", RATE_LIMITED_MESSAGE, None, None)
            .expect("a RATE_LIMITED failure must produce a tip");
        assert!(text_only.contains("retry after 45 ms"), "got: {text_only}");

        // Neither source reports a delay: the tip still names the problem.
        let no_delay = failure_tip_for(
            "click",
            "ERROR: [RATE_LIMITED] rate limit exceeded for browser_click (limit 10)",
            None,
            None,
        )
        .expect("a RATE_LIMITED failure must produce a tip");
        assert!(no_delay.contains("rate limit exceeded for 'click'"), "got: {no_delay}");
        assert!(no_delay.contains("retry after a short wait"), "got: {no_delay}");
        assert!(
            !no_delay.contains("retry after 0 ms"),
            "a missing delay must not be rendered as 0 ms: {no_delay}"
        );
    }

    #[test]
    fn test_failure_tip_uses_the_structured_code_when_the_text_has_none() {
        let tip = failure_tip_for("click", "rate limit exceeded", Some("RATE_LIMITED"), Some(300))
            .expect("the structured errorCode alone must be enough");
        assert!(tip.contains("retry after 300 ms"), "got: {tip}");
    }

    #[test]
    fn test_failure_tip_session_codes() {
        let unhealthy = failure_tip_for(
            "goto",
            "ERROR: [SESSION_UNHEALTHY] the browser of session s-1 exited",
            None,
            None,
        )
        .expect("SESSION_UNHEALTHY is actionable");
        assert!(unhealthy.contains("unhealthy") && unhealthy.contains("'goto'"), "got: {unhealthy}");

        let not_found = failure_tip_for(
            "goto",
            "[SESSION_NOT_FOUND] No active session",
            None,
            None,
        )
        .expect("SESSION_NOT_FOUND is actionable");
        assert!(
            not_found.contains("no live session for 'goto'"),
            "got: {not_found}"
        );
    }

    #[test]
    fn test_failure_tip_timeout_from_a_busy_backend() {
        // The client's own request timeout carries no backend error code, but it
        // is exactly what a first-use storage initialization looks like.
        let client_side = failure_tip_for(
            "htmlsnapshot",
            "HTTP request timed out [tool=html_snapshot_capture]",
            None,
            None,
        )
        .expect("a request timeout is actionable when the backend may be warming up");
        assert!(
            client_side.contains("'htmlsnapshot'") && client_side.contains("first fetch-backed call"),
            "got: {client_side}"
        );

        let backend_code = failure_tip_for("crawl", "ERROR: [TIMEOUT] no progress", None, None)
            .expect("the backend's own TIMEOUT code is actionable");
        assert!(backend_code.contains("'crawl'"), "got: {backend_code}");
    }

    #[test]
    fn test_failure_tip_evaluate_deadline_points_at_wait() {
        // 2026-10-29 Gate: `eval --await` on a 35s page-side sleep failed with
        // `[INTERNAL] browser_evaluate failed: No response | Runtime.evaluate | #14, (PT30S)`,
        // and no --timeout could change it.
        let message = "Error: [INTERNAL] browser_evaluate failed: No response | Runtime.evaluate | #14, (PT30S)";
        let tip = failure_tip_for("eval", message, None, None)
            .expect("the 30s evaluate deadline is actionable");
        assert!(tip.contains("'eval'"), "got: {tip}");
        assert!(tip.contains("30s page-evaluate deadline"), "got: {tip}");
        assert!(tip.contains("wait --selector") && tip.contains("wait --fn"), "got: {tip}");

        // A plain internal error still gets no tip.
        assert_eq!(
            failure_tip_for("eval", "ERROR: [INTERNAL] unexpected failure", Some("INTERNAL"), None),
            None
        );
    }

    #[test]
    fn test_failure_tip_emits_nothing_for_success_or_unactionable_failures() {
        // A successful call never produces a tip, even when its output happens
        // to mention a failure code in prose.
        assert_eq!(failure_tip_for("click", "Clicked element e5", None, None), None);
        assert_eq!(
            failure_tip_for("click", "Clicked element e5", None, Some(45)),
            None
        );
        // INTERNAL and argument errors have no CLI-side remediation.
        assert_eq!(
            failure_tip_for("click", "ERROR: [INTERNAL] unexpected failure", Some("INTERNAL"), None),
            None
        );
        assert_eq!(
            failure_tip_for(
                "click",
                "ERROR: [INVALID_ARGUMENT] selector must be a string",
                None,
                None
            ),
            None
        );
    }

    #[test]
    fn test_failure_tip_token_budget_names_both_knobs() {
        // A budget abort is actionable in two different ways and the two knobs are
        // easy to confuse: the per-task flag vs the process-wide key.
        let structured = failure_tip_for(
            "agent-result",
            "Token budget exceeded: consumed 5,006,041 tokens",
            Some("TOKEN_BUDGET"),
            None,
        )
        .expect("a budget abort is actionable");
        assert!(structured.contains("--token-budget"), "got: {structured}");
        assert!(structured.contains("agent.token.budget.total"), "got: {structured}");
        assert!(structured.contains("--resume"), "got: {structured}");

        // An older payload carries the reason as prose only: the tip must still fire.
        let prose = failure_tip_for(
            "agent-result",
            "IllegalStateException: Token budget exceeded: consumed 5,006,041 tokens",
            None,
            None,
        )
        .expect("prose-only budget aborts must still get a tip");
        assert!(prose.contains("--token-budget"), "got: {prose}");
    }
}

#[cfg(test)]
mod cursor_tests {
    use super::*;

    #[test]
    fn cursor_advances_across_invocations() {
        let dir = tempfile::tempdir().unwrap();
        let seen: Vec<usize> = (0..7).map(|_| next_tip_index(dir.path(), 3)).collect();
        assert_eq!(seen, vec![0, 1, 2, 0, 1, 2, 0]);
    }

    #[test]
    fn corrupt_cursor_restarts_at_the_first_tip() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(TIP_CURSOR_FILE), "not-a-number").unwrap();
        assert_eq!(next_tip_index(dir.path(), 4), 0);
        assert_eq!(next_tip_index(dir.path(), 4), 1);
    }
}

