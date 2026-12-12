---
title: "Agent — Autonomous Browser Task Execution"
description: "Reference for agent commands (run, status, result), extract, and summarize. Submit natural-language tasks for autonomous browser execution driven by an LLM."
tier: procedure
---

# Agent — Autonomous Browser Task Execution

Submit natural-language tasks and let Browser4's AI agent plan and execute browser actions autonomously. Supports both asynchronous multi-step tasks (`agent run`) and synchronous single-page operations (`extract`, `summarize`).

## Prerequisites

Agent commands require an LLM API key, which must be visible to the **Browser4 backend server** process (the CLI only sends HTTP requests to the backend; the backend calls the LLM). When the CLI auto-starts the backend, set the key in the CLI's own environment before the first launch. Configure one provider via environment variables:

| Provider | Required Variables |
|---|---|
| DeepSeek | `DEEPSEEK_API_KEY` |
| OpenRouter | `OPENROUTER_API_KEY`, `OPENROUTER_MODEL_NAME`, `OPENROUTER_BASE_URL` |
| Volcengine (ByteDance) | `VOLCENGINE_API_KEY`, `VOLCENGINE_MODEL_NAME`, `VOLCENGINE_BASE_URL` |
| OpenAI-compatible | `OPENAI_API_KEY`, `OPENAI_MODEL_NAME`, `OPENAI_BASE_URL` |
| Aliyun Qwen (DashScope) | `OPENAI_API_KEY`, `OPENAI_MODEL_NAME`, `OPENAI_BASE_URL` |

The table covers the common entries. The bundled catalog has 21 providers — adding Anthropic,
Gemini, Groq, Moonshot, Zhipu, MiniMax, Tencent Hunyuan, Baidu Qianfan, Together, Mistral,
xAI, Perplexity, Fireworks, Baichuan, Yi and StepFun — with their exact variable names,
default model and base URL in [Providers](../../../docs/config.md#providers).

```bash
# Set in the environment of the process that runs the backend server.
export DEEPSEEK_API_KEY=sk-xxxxxxxxxxxxxxxxxxxxxxxx
```

> The key must reach the backend server process, not just your CLI shell: `browser4-cli doctor` confirms "✓ LLM is configured", and `doctor --fix` writes a commented template (`~/.browser4/config/conf-enabled/application-private.properties`) without touching an existing file. Configure **exactly one** provider — leftover keys compete in Browser4's provider order (`deepseek` > `openai` > `groq`); `doctor` names the winner (`Selected key`) and the model (`Active model`), and `llm.provider.deny.list=deepseek` excludes one. See [LLM configuration](../../../docs/config.md#which-provider-is-used). Without a valid key, `agent run` fails fast with a clear error.

### Missing key — agent playbook

When the user asks you to configure an LLM key, or an AI command failed with
`LLM API key is not configured`, work through these steps and keep the secret in the user's
hands:

1. `browser4-cli doctor` — read `Configured keys`, `Selected key` and `Active model`. No key
   at all means "configure one"; a key listed but not the expected one means a leftover key is
   winning (see [which provider is used](../../../docs/config.md#which-provider-is-used)).
2. `browser4-cli doctor --fix` — materialize the commented template and give the user its path
   (`~/.browser4/config/conf-enabled/application-private.properties`). When the file already
   exists `--fix` leaves it untouched, so edit that file instead of expecting a fresh one.
3. Ask the user to paste the key into that file (dotted form, exactly one provider) or to
   export it in the shell that starts the backend. Never ask for the key in chat, never echo
   it, and never place it in a command that lands in shell history or a log.
4. `browser4-cli stop`, then run any command so the backend restarts and re-reads the file.
5. `browser4-cli doctor` again — confirm `Selected key` / `Active model` — then retry the
   original AI command.

`browser4-cli config set` cannot store provider credentials (it covers CLI defaults and the
agent token limits only), so do not reach for it as a shortcut. When you drive Browser4 over
MCP instead of the CLI, the backend is a long-lived process you did not start: you can
diagnose and instruct, but the key must be set by whoever starts that backend — and a
reconnect does not re-read it, only a backend restart does.

## Quick Start

```bash
browser4-cli agent run "Open browser4.io and summarize the hero section"
# agent run prints a UUID task id (e.g. 3b27930e-48bc-4460-aae7-be521f0a9194)
browser4-cli agent status <task-id>   # poll until "status": "done"
browser4-cli agent result <task-id>
browser4-cli agent supervise <task-id>  # judge the run: converging? about to be judged failed?
```

`agent status` answers "is it alive", `agent result` answers "what did it produce", and
`agent supervise` answers the two questions neither can: **is the run approaching the goal**
(tool calls next to the file mutations, the read-only streak) and **will it be judged done**
(the finish gate's verdict and violations, the failing `coding.verify` checks, the repair
round, the isolation decision). It also lists pending `coding.requestAccess` approvals with
the line that approves them, and reports the step log's retained window (`resynced` when a
reader fell behind). `--json` returns the same facts as one object.

> The three sources it aggregates are public: `command_status` (its envelope now carries
> `mutations`, `readOnlyRounds`, `failureDetail` and the run's `goal`), `GET /api/commands/{id}/stats`
> and `GET /api/commands/{id}/events` (decision steps with a bounded `detail`), plus
> `GET /api/agent/{id}/access`. An MCP-only client reaches the same facts through
> `command.events` / `command.stats` / `command.input` / `command.goal`; there is no
> CLI-only magic here.

### When the run asks a question: `system.askUser` → `agent answer`

A run may need something only the operator knows (a missing choice, which of several
matches, where a credential should go). Instead of guessing it calls `system.askUser` and
**blocks** inside the tool. The status word stays `running` — waiting is not a lifecycle
state — and the status envelope carries the live question as `pendingQuestion`
(`questionId`, `question`, `options`, `allowFreeText`, `askedAt`, `expiresAt`).
`agent status`, `agent run --wait`, `agent run --follow`, `agent supervise` and the
interactive session all say so explicitly instead of looking like a slow model.

```bash
browser4-cli agent status <task-id>                    # note pendingQuestion.questionId
browser4-cli agent answer <task-id> --question-id <qid> "Shanghai"

# interactive (`agent run -i`): plain lines still steer; answer with a slash command
/answer Shanghai
```

`--question-id` is what keeps a late answer off whatever the agent asks next: a mismatch
is refused (`409`) instead of delivered. The same channel exists outside the CLI — the web
console renders the question as an in-place card (`?task=` restores it with the run), and
MCP clients call `command.answer`. Answers are plain data and grant no capability; file,
network and shell access still go through `access` / `approve`.

An unanswered question is **not** a task failure. After `timeoutSeconds` (default 300 s,
`browser4.agent.askUser.defaultTimeoutSeconds`) the tool returns `not answered: timeout`;
if the task ends first it returns `not answered: task cancelled`. The model gets that as an
ordinary tool result and keeps going (`browser4.agent.askUser.enabled=false` disables the
tool). Only one question may be pending per task; a second `askUser` is rejected rather
than queued.
### The full audit trail: `agent trace`

The step log is a **summary** — bounded, previewed, safe to follow live. `agent trace <task-id>`
reads the **audit trail** the run wrote to disk: the exact prompt the model saw in each round,
one line per executed tool with complete arguments and output, the provider's usage per request,
the page timeline and the compaction ledger. It is keyed by the agent's own uuid on the backend
(hence the task-id → trace mapping this command exists for).

```bash
browser4-cli agent trace <task-id>                                  # what the run left behind
browser4-cli agent trace <task-id> --file cli-tool-trace.jsonl      # page one artifact
browser4-cli agent trace <task-id> --file cli-tool-trace.jsonl --offset 200 --limit 200
browser4-cli agent trace <task-id> --json                           # the served envelope
```

Without `--file` it lists the artifacts (name, size, last write) and the run directory; with
`--file` it prints the lines **verbatim** with a `lines 1-200 of 3401` header and the `--offset`
that continues. `--json` prints what the backend served, so a script never parses the table.

Credential-bearing values are redacted **when the trace is written** (tool arguments and outputs,
typed values for password fields, URL query parameters, every prompt message) and **again when it
is read**, so a typed password never appears in the output. A missing trace is a loud error with
its two causes: tracing was off (`AgentConfig.logInferenceToFile=false`), or the retention policy
(`browser4.agent.trace.retentionDays`, default 7) already removed it. The endpoints are public
too — `GET /api/commands/{id}/trace` (list) and `GET /api/commands/{id}/trace/file?name=&offset=&limit=`
(page) — so any MCP-only client or dashboard reads the same files.

## When to Use

Use **agent** for natural-language tasks where you describe what you want without specifying click/fill/snapshot steps. Use **extract**/**summarize** for synchronous single-page LLM-powered extraction. For deterministic extraction with CSS selectors, prefer `htmlsnapshot get` or `htmlsnapshot query` (no LLM key needed).

## How It Works

`agent run` submits a natural-language task to the Browser4 backend, which uses an LLM to plan and execute browser actions autonomously. The agent reasons about the page, discovers elements, and adapts — it does not need refs or step-by-step instructions. Tasks run asynchronously; poll with `agent status` and fetch results with `agent result`. `extract` and `summarize` are synchronous variants that operate on the current page.

### Where the agent browses, and where it writes

The agent runs **on the backend**, driving the session's own browser through its bound driver — never a second browser you can attach to. `agent run` targets the CLI's session: `-s <name>` when given, else the unnamed slot (including a browser attached via `attach --extension` / `attach --cdp`), or the sole recorded `swarm create` session; `--coding` tasks run with no browser at all. The browser launches **lazily** — submitting opens nothing, the first page-needing tool call starts it — so a
task driving an attached browser through `b4.run("goto …")` opens **no additional browser**. An attached session whose browser is not connected never falls back to a fresh Chrome; the page tool fails with a re-attach instruction.

Two consequences matter in practice:

- **The submission echoes the binding, and so does the backend log.** The CLI prints `Task submitted: <id> (session=<sid>, <connection>)` or `(no session — a session-less task)`; `--json` carries `session_id`/`session_connection`, `--ndjson` puts `sessionId`/`connection` on the `task.submitted` line. The authoritative log lines are `tool.call start … tool=command_run session=<browser session>` and `Submitting agent task <task-id> (session=<browser session>)` — both must carry the session id the
  CLI reported. Lines naming the agent's own session use `agentSession=` — a second, unrelated UUID (the agentic session), never the browser session.
- **Its navigation is not visible in your session's tab list.** The backend saves the URL you were on before the task and navigates back to it when the task ends, so `tab list`, `page info` and `snapshot` keep showing your own page and the agent's intermediate pages never appear there. Observe its work through `agent status` (step count and message) and through the artifacts it reports.
- **Its deliverables are files, not always fields.** When a task says "extract X", the agent usually writes the data into a file under its own per-task **workspace** and returns a short summary. `agent result` names that directory (`workspace`) and lists the files the agent reported (`filesChanged`), so the deliverable is reachable without searching the backend's app-data tree by hand:

```bash
browser4-cli agent result <task-id>
# Summary
#   Extract the subject's biography and save it as markdown.
# Key findings (1)
#   • Born 31 January 1956 in The Hague
# Files written (1) · workspace: C:\Users\me\.browser4\...\agent\2026\10\15\<uuid>\workspace
#   guido_van_rossum.md
```

`--json` prints the same data as one machine envelope instead.

The workspace lives on the backend machine (copy the artifacts when it is remote). Each task gets its **own** directory (`<agent data dir>/workspace.<task-id>`), so an earlier run's files are never misreported as this run's deliverables; `--resume <task-id>` keeps the interrupted task's workspace, `--shared-workspace` restores the old shared `<agent data dir>/workspace`, and `--fresh-workspace` is the default behaviour already. Input copying, the read rules and the deliverable format are in
[agent-workspace.md](agent-workspace.md).

**Coding tasks are different in one visible way.** `--coding` runs in an isolated **git
worktree** of the checkout (`<repo>/.browser4/worktrees/<task-id>`) and merges the
change into the main repository as a patch only when `coding.verify` passes. So
`agent result` reports `workspace` = the **main repository** (where the change landed),
`isolatedWorkspace` = the worktree, and `merge` = `applied` | `refused` | `pending`;
`refused` means nothing was applied and the run's files exist only in the worktree.
`--shared-workspace` is refused for `--coding` (a shared directory is not a worktree), and
`b4w recover` can revert one task's patch without touching anything else.

A worktree that still holds unmerged work is kept: the sweep only reclaims trees whose
manifest proves the task merged, so a refused/failed/cancelled run is never deleted by
age (`b4w recover --status` lists them, `b4w recover --prune --force` removes them
deliberately). `--resume` therefore continues in the interrupted task's own tree, and
fails with a clear message if that tree is gone — it never silently starts a fresh one.

### Browser channel selection (mandatory)

Which browser a browsing task drives is decided explicitly before it drives anything: without
this, the first `b4.run("goto …")` launched a fresh headless Chrome, and which session held the
login depended on the model remembering `discover`. The engine now runs that step itself:

1. **The environment is collected first.** Before the first model round the backend runs
   `browser4-cli discover --no-recommend` (same backend/session namespace as `b4.run`; 30 s
   deadline, 45 s outer bound, 3 s sessions cap, 30 s listing reuse) and puts the listing — CDP-ready browsers,
   managed sessions — into the system prompt. Each CDP browser reports `PROFILE`, `AUTH` and
   `SESSION`: `PROFILE` is the profile it runs (`default profile` = the user's daily browser,
   `dedicated (custom)` = an automation profile), `AUTH` is the tier (`🟢 ok` / `🟡 risky` /
   `🟡 unknown`), and `SESSION` names the CLI session(s) already bound to that port — re-attach
   that name instead of creating a second session. A failed or timed-out listing becomes one
   `environment unavailable: …` line; the task is not stopped.
2. **The model picks the channel in one call:** `b4.selectChannel(command, reason)`.

   | `command` | Use it when |
   |---|---|
   | `reuse` | the task needs no browser of its own (a command that starts its own, e.g. `swarm`), or the session the task was given is already the right one — nothing is attached or opened |
   | `attach --cdp <port>` / `attach --extension` | an existing browser already holds what the task needs |
   | `open [--headless\|--headed] <url>` | nothing to attach to — the last resort |

   **A channel the task text names wins.** When the task says which browser, port, session or
   window to use (`use 9222`, "the Chrome I'm logged into", a visible window, `-s work`), the
   command must be exactly that; the recommendation at the end of the listing is a fallback for a
   task that names none. On a conflict, `reason` quotes the user's own words.

   The rest of the choice follows a fixed precedence — a later rule never overrides an earlier
   one, and efficiency never buys away authorization:

   | # | Rule | Effect |
   |---|---|---|
   | 1 | Explicit user instruction | use that channel exactly, or report why it failed |
   | 2 | Authorization | never take over a daily browser (`AUTH=🟡 risky`, `PROFILE=default profile`) for a task that does not need its logins |
   | 3 | Task requirements | existing login, page state that must survive, profile isolation, capabilities |
   | 4 | Resource reuse | an authorized dedicated browser or a healthy managed session that satisfies 1–3 |
   | 5 | Cost | processes and connections, only once 1–4 are satisfied |

   Authentication is low-interference: `--require-login <url>` runs `auth check` after binding;
   `AUTH_UNVERIFIED` warns (not logged out), `AUTH_INSUFFICIENT` is confirmed absent,
   `--strict-login` refuses until verified; `reuse` without a browser refuses commands.

   A global `-s <name>` may precede the command. `reason` names what in the task or the listing
   makes this the channel (the audit record); the command is awaited to its timeout, never a job.

   **Resources are leased per run.** A slot or endpoint another live run drives is refused with
   `RESOURCE_BUSY` (released at task end, on `close`, or after 30 min); parallel tasks use `-s <name>`.
   A zero-page attach (`ENDPOINT_NO_PAGE_TARGETS`) retries the SAME channel once with `--create-tab`.
3. **Only a successful command unlocks the gate.** Until then `b4.run` answers
   `PERMISSION_DENIED | code=CHANNEL_NOT_SELECTED` for everything except read-only probes
   (`discover`, `attach --list`, `list`, `status`, `version`, `help`, any `--help`) and `close` — a
   `batch --json` payload on its stdin is checked step by step. A failed `attach` (slot taken, port
   closed) keeps the gate closed and returns the CLI's error plus one typed `[channel-failure code=…]` line:

   | Code | Means | What to do |
   |---|---|---|
   | `CDP_CONNECTION_FAILED` | port closed, refused, timed out | re-probe with `discover`, retry **the same** channel |
   | `CHANNEL_NOT_FOUND` | unknown/unsupported channel | re-probe, pick from the new listing |
   | `RESOURCE_BUSY` | the slot/endpoint is leased to another live run (or the unnamed slot is taken) | wait for that task or `close` a slot you own; give each parallel task its own `-s <name>` |
   | `AUTH_INSUFFICIENT` | this browser has no route to the login (e.g. the extension relay is not installed there) | pick a channel that already holds the login, or report it as out of reach |
   | `CHANNEL_SELECTION_FAILED` | anything else | read the error and fix the command |

   A technical failure may be retried on the same channel; an authorization failure may not be
   routed around by picking another browser. A command chain (`;`, `&&`, `|`) or a parenthesised
   command counts as one command per separator: it is refused until the channel is selected,
   because its later commands would otherwise hide behind the first — pass a `batch --json`
   command list on `b4.run`'s stdin to run several commands in one call.
4. **`attach` and `open` exist only in `b4.selectChannel`** — for the first choice and for every
   later switch; `b4.run` refuses them with `code=COMMAND_NOT_ALLOWED` before and after a
   selection. To switch browsers mid-task, `close` first (it releases the unnamed slot), then call
   `b4.selectChannel` again with a new reason.

`selectChannel` is an ordinary tool call in the step stream, so `agent run -i`, `agent status`
and the web console show it like any other step. Each successful selection also writes one
structured JSON log line (`browser.channel.selection {"policyVersion":"1.0","taskId":…,
"selection":{"action":"attach","target":"cdp:9222",…},"reason":…}`) **and** one
`browser.channel.selected` step on the task's own log — same decision, `reason` redacted — so
selections can be audited and grouped per channel (`agent trace`, the console). A literal
`browser4-cli …` call through `coding.shell` is judged by the same gate, so it is no way around
it (best effort: the program name in a command line and inside an inline script body, but not in
a script *file* it would have to read). `--resume` walks the flow again (usually `reuse`);
`--coding` tasks are exempt. Set `browser4.agent.channelSelection.enabled=false` on the backend to restore the old behaviour.

### Cost control (`--token-budget`, `--follow` usage lines)

A run is capped at `agent.token.budget.total` (**5M cache-miss tokens** by default) and aborts with `TOKEN_BUDGET` before it can burn unbounded provider credits. The cap counts **cache-miss prompt tokens + output tokens**: prompt-cache reads cost ~10% of the input price and are *not* charged, so a long loop that re-sends a mostly cached prefix no longer aborts a run that actually costs little. Uncached prompt (Anthropic's cache *writes* included) and output stay charged; a provider that reports no cache details charges its whole prompt — an unknown cache is never treated as a hit. Two different knobs:

| Knob | Scope | Use it when |
|---|---|---|
| `agent run … --token-budget <n>` | **this task only** (a per-run override; cleared when the task ends) | one long task legitimately needs more (or less) than the default |
| `config set agent.token.budget.total <n>` | process-wide: every later task on this backend | the operator wants a new default |

`--token-budget 0` means unlimited (accounting only). `--follow` reports the spend:

```text
[04:31] budget 412.0k / 5.00M (8%) · cache 331.8k (81%) · 37 requests
[12:02] budget 4.02M / 5.00M (80%) · cache 3.62M (90%) · 118 requests ⚠ 80% of the cache-miss budget used
[15:24] ✖ cache-miss token budget exhausted: 5.01M / 5.00M — the run is being aborted
```

The first number is the **charged** amount (cache-miss prompt + output), not the raw token total — that is why the line says `budget`. The progress line is throttled (every 10 requests or 15s); the 80% warning appears once and the abort line names both numbers. The `cache` part is the run's prompt-cache hit ratio (cache-read tokens ÷ prompt tokens) and appears only when the provider reports cache details — a provider that reports none stays silent rather than claiming `0%`. `--ndjson` carries the same information as `effectiveTokenBudget` + `cumulativeTokens` on every `run.usage` line, plus `cachedInputTokens` / `cacheWriteInputTokens` when the provider disclosed them. `cumulativeTokens` is the **charged** amount (cache-miss prompt + output, what the budget enforces); `inputTokens` on the same line stays the raw prompt count, so the two differ exactly by the cache reads. `agent result --json` reports the budget as `result.effectiveTokenBudget`.

**A budget abort is resumable** — the run's workspace, files and progress are already on disk. In `-i` the failure is followed by a numbered choice that resumes the task with a **doubled** cap; typing `1` runs the command on the right, the resume re-uses the interrupted task's workspace and instruction, and the new task shows as `▶ resume <old> → task <new>`:

```text
✖ failed · 3b27930e · 12.1s — token_budget: Token budget exceeded (cache-miss accounting)…
likely next steps (type a number, or your own task):
  1) continue with a 10.00M cache-miss budget
  2) find out why it failed
  3) review the 1 changed file(s)
```

Scripted runs use the one-liner the failure line prints — `browser4-cli agent run --resume <task-id> --token-budget 10000000` — and `/resume [--budget <n>] [task-id]` continues any resumable failure (`NOOP_LIMIT`, a cancellation), not just budget aborts.

**After every task the session predicts what you want next** and prints 2–3 numbered *tasks*, not internal commands — type the number to run one, or type your own task. The offers come from what the run actually produced, most-predictive first: the model's own `nextSuggestions` from its completion report (`system.taskComplete` — it just did the work and knows what is left); an open `problems` entry (`fix what it left open: …`); and deterministic intents derived from the payload — a coding run that changed files offers `review the N changed file(s)`, `run the <module> tests`, `commit the change`, a browsing run offers `dig into: <finding>` and `save the result to a file`, a failure offers `find out why it failed` and (when it cannot be resumed) `try the same task again`, and a resumable one offers `continue with a … budget` first.

The block never spends a slot on `/stats`, `/result` or `/new`: those are in `/help`, and a menu slot spent on the CLI's own bookkeeping is a slot not spent on the work. Piped stdin (no TTY) gets no menu — a numbered choice a script cannot answer would only be noise — and the `resume:` hint line keeps carrying the exact command.

### Permissions (`--access`)

A task's coding tools run under one access **preset** (`full` / `write` / `read-build` / `read`), and a refused step can be approved out of band through `coding.requestAccess` plus the operator endpoints. The preset table, the `PERMISSION_DENIED | code=...` catalogue, the approval/rail rules, the unattended default and the task-scoped reset are in [agent-access.md](agent-access.md).

**Reads are wider than writes.** Browser4's own data root (`~/.browser4`: logs, task data, per-task workspaces, its `tmp/`), `~/.browser4` itself even when a managed checkout moved its data root under `<home>/workspaces`, the CLI workspace owning `<app data>`, the source checkout, and any folder added with `-Dbrowser4.agent.readPaths=…` are readable from every task — read-only, whatever the preset. The write scope outside the workspace is the checkout a task's workspace **mirrors** (a self-development task edits the code it runs from; the protected rails still apply), plus the other task workspaces a run may write (below). `coding.permissions` lists them; see [agent-access.md](agent-access.md#readable-roots--browser4s-own-folders).

**Two layers, one boundary.** The preset and the string checks (`pathGuard`, `workspaceBoundary`, `allowExternalAccess`) decide what the model may *spell* — they are fast-fail and advisory, not enforcement. The boundary is the **execution sandbox**: `coding.shell` and `coding.runCode` run inside it whenever `browser4.agent.sandbox` selects a backend other than `off`, and on the two backends that can execute them the **file mutations** (`coding.write` with `mode=append`, `coding.replace`/`editLines`/`delete`/`mkdir`/`copy`/`move`/`revert`) do too — each change is performed by a child inside the boundary, so an outside write is refused by the OS, not only by the path check. `b4.run` is a *product* channel: it stays inside the boundary on `windows-low-il`/`windows-acl`, and on the browse AppContainer — which cannot read the profile or reach the host's `127.0.0.1` — it keeps its launch in the backend and `coding.permissions` lists it as not covered. Reads stay in the backend on purpose (in coding mode "read like the user" *is* the goal). A fresh Windows installation defaults to `windows-acl`; existing installations and Linux/macOS stay `off` until switched. When the
sandbox is active, an OS denial reaches the model as `PERMISSION_DENIED | code=SANDBOX_DENIED | tool=… | needed=…` (raw evidence stays in the log), and an unavailable sandbox — missing account or credential, failed ACLs, failed write probe, unknown id — **fails the task**; there is no unsandboxed fallback. Switch values, defaults, the ACL matrix, the account property and the `off` rollback are in [config.md](../../../docs/config.md).

### Naming the workspace (`--workspace`)

`agent run "<task>" --workspace <dir>` runs the task **in place** in an existing directory you name:
the agent reads and writes it directly, nothing is copied in or merged out, and Browser4 never
creates, archives or sweeps it. `--coding` keeps its meaning but still runs in place (no worktree,
no merge) — which is why the backend's own checkout is refused there — and the flag cannot be
combined with `--resume` or `--shared-workspace`. In `-i` the directory applies to every task of the
session and the banner names it. See
[agent-workspace.md](agent-workspace.md#the-directory-you-name---workspace).

### Extra folders (`--add-dir`)

A task's boundary is its own workspace, its mirrored module roots, the other task workspaces it may write (see below) and the readable roots. A folder that lives somewhere else is granted per task — repeatable, must already exist, task-scoped, `--access` still bounds it and the OS sandbox agrees; `-i` adds `/add-dir`. See [agent-workspace.md](agent-workspace.md#extra-folders-granted-with---add-dir).

**Other tasks' workspaces are writable by default.** A run may write
`<agent data>/agent/<yyyy>/<MM>/<dd>/<uuid>/workspace[.<task-id>]` of other tasks (newest 7 days, at
most 64 roots) so a deliverable can be handed on or a previous run finished; `workspace.archive`,
`agent/skills` and isolated worktrees stay out, and the preset still bounds it. The cost of the
default: a run can overwrite or delete another task's deliverable, so `filesChanged` proves the files
it names were **written by** this run, not **produced** by it.
`-Dbrowser4.agent.allowTaskWorkspaceWrites=false` restores the workspace-only boundary together with
the attribution guarantee. See
[agent-workspace.md](agent-workspace.md#other-tasks-workspaces).

## Patterns

### 1. Asynchronous Multi-Step Task

```bash
browser4-cli agent run "Go to amazon.com, search for 'wireless headphones', extract the top 5 product titles and prices"
browser4-cli agent status <task-id>   # poll until "status": "done"
browser4-cli agent result <task-id>
```

**Writing tasks:** Describe **what** you want, not how. Good: "extract the top 5 product titles and prices." Avoid step-by-step ref-based instructions.

### 2. Wait for Completion (Optional)

`agent run --wait` blocks until the task reaches a terminal state, then prints the result. The window defaults to 600s — browsing agents routinely exceed it — and is tuned per invocation with `--wait-timeout` (seconds) or globally with `BROWSER4_CLI_AGENT_WAIT_TIMEOUT_SECS`. When it expires the CLI exits non-zero but the task keeps running server-side and stays tracked locally, so pick it up later:

```bash
browser4-cli agent run "Find a STEM toy for a 10-year-old girl on amazon.com" --wait --wait-timeout=1800
browser4-cli agent list          # the timed-out task stays listed as processing
browser4-cli agent status <task-id>
browser4-cli agent result <task-id>
```

### 3. Poll Status

```bash
browser4-cli agent status <task-id>
```

Returns the **shared task envelope** — the same shape every long-running tool (`crawl`, `swarm`, `command`) answers with:

```json
{"taskId":"3b27930e-48bc-4460-aae7-be521f0a9194","status":"running","statusCode":202,
 "message":"Agent planning next action","processed":3,"elapsedMs":184512,
 "statusTool":"command_status","resultTool":"command_result","cancelTool":"command_cancel"}
```

| Field | Meaning |
|---|---|
| `taskId` | The task id (also printed by `agent run`) |
| `status` | `queued` \| `running` \| `done` \| `failed` \| `cancelled` — the **only** field to branch on |
| `statusCode` | The backend's own code (200 done, 404 no such task, 417 failed) |
| `message` | Human-readable progress while the task is healthy |
| `processed` | Agent progress: the live tool-call count while a CLI tool-loop run is in flight, or the recorded step count once steps were written |
| `elapsedMs` | How long the task has been running, so a long `running` is distinguishable from a just-started one |
| `error` | Present only when `status` is `failed` |
| `statusTool` / `resultTool` / `cancelTool` | The MCP tools a generic client should call next |

**Terminal check:** poll until `status` is `done`, `failed` or `cancelled`. `queued`/`running` mean "keep polling". Do not wait for the pre-4.14 `processState`/`isDone` fields — the envelope above is the contract, and a task that is `done` never changes again.

An unknown id answers `{"status":"failed","statusCode":404,...}` with the reason in `error`, which `agent status`/`agent result` report as `No agent task found with id '…'` and exit non-zero.

`agent list` renders the same knowledge as local labels — `queued`, `processing`, `completed`, `failed (<code>)`, `cancelled` — refreshed from the backend on every call, so its STATUS never contradicts `agent status`. `agent channels` aggregates the persisted `browser.channel.selected` steps (action/target, login verdict, measured duration) without needing a browser.

### 4. Fetch Results

```bash
browser4-cli agent result <task-id>
browser4-cli agent result <task-id> --json   # envelope + payload as one JSON object
```

Always confirm completion via `agent status` first — incomplete tasks may return empty or partial results.

The payload is the agent's **completion report**, not just a summary:

```json
{"taskId":"…","status":"done","processed":7,
 "result":{"summary":"…","keyFindings":["…"],"filesChanged":["report.md"],
           "problems":[],"workspace":"…/agent/2026/10/15/<uuid>/workspace"}}
```

`result.summary` is what the agent reported; `keyFindings` and `filesChanged` carry the deliverable itself, and `workspace` is the directory its tools wrote into. Human output renders all three as sections (see [Result rendering](agent-progress-sessions.md#result-rendering)) — a task whose answer is a file is usable without filesystem archaeology; `--json` keeps the envelope above for machines.

### 5. Composing with Standard Commands

```bash
browser4-cli open https://app.example.com
browser4-cli state load auth.json
browser4-cli agent run "Navigate to the reports dashboard, extract all monthly metrics, and summarize trends"
```

### 6. Synchronous Extraction (extract)

```bash
browser4-cli extract "product name, price, ratings"
browser4-cli extract "all article headlines and authors" --schema '{"fields":[{"name":"title","type":"string"},{"name":"author","type":"string"}]}'
```

**Output destination:** `extract` saves its result to a **timestamped file** (`.browser4-cli/snapshot/extract-*.txt` under your working directory) and prints only a link — it does **not** echo the payload to stdout by default. Add `--stdout` (or `--raw`) to print the extracted content directly, or `--filename <path>` to choose the saved path. When `--schema` is given, the requested fields arrive as plain **top-level JSON** — both in the saved file and on stdout — so
`extract "..." --schema @schema.json --stdout` can be piped straight into JSON consumers.

### 7. Synchronous Summarization (summarize)

```bash
browser4-cli summarize "summarize the product reviews"
browser4-cli summarize --selector "#content"
```

### 8. Resume an Interrupted Task

A task that died with the backend (crash, restart, `stop`) leaves a checkpoint: its instruction, its workspace and the files already written. Resume it instead of paying for the same work again:

```bash
browser4-cli agent run --resume <task-id>              # continue the checkpointed task
browser4-cli agent run --resume <task-id> "also capture the price"   # add an instruction
```

The new run **reuses the interrupted task's workspace** (so the rows/files it wrote are there), inherits its `--coding`/`--access` flags, and its prompt lists those files with a "do not start over" instruction. The id must be known to the *same backend* — after a restart the interrupted row is restored as failed, which is exactly the checkpoint resume reads. An unknown id fails the new task with a clear message instead of silently starting from scratch.

## Live Progress and the Interactive Session

`agent run` (the task id, poll later), `--wait` (a progress line, then the result),
`--follow` (every step as it happens) and `agent run -i` (an interactive session) all submit
the same async task. The step and `--ndjson` shapes, result rendering, the completion line,
the session's context, steering and slash commands (including `/stats`), backend
requirements and step-stream failure handling are in
[agent-progress-sessions.md](agent-progress-sessions.md).

## The goal and the plan (`/goal`)

Every task runs under a **goal** with an optional plan, rendered into every model request and
replaceable only by the operator. The `/goal` command, the REST/MCP surfaces and the
configuration keys are in [agent-progress-sessions.md](agent-progress-sessions.md#the-goal-and-the-plan-goal).

## Flags

| Flag | Applies to | Description |
|------|-----------|-------------|
| `--wait` | `agent run` | Block until the task reaches a terminal state, then print the result |
| `--wait-timeout <secs>` | `agent run` | Wait window in seconds (default 600 for `--wait`; no cap for `--follow`) or a cap for `--follow` |
| `--follow` | `agent run` | Stream the task's steps while waiting, then print the result. Ctrl+C cancels the task |
| `--ndjson` | `agent run --follow` | Emit one JSON object per line (submission, every step, the final result) instead of human lines |
| `-i`, `--interactive` | `agent run` | Open an interactive session ([details](agent-progress-sessions.md)); an optional task runs immediately |
| `--continue` | `agent run -i` | Resume the session the last interactive run recorded, so its conversation continues (the backend keeps it for `browser4.agent.session.contextTtlMinutes`, 12 h by default). Cannot be combined with `-s`; the banner prints the id to pass as `-s` instead |
| `--coding` | `agent run` | Explicitly mark the task as a coding task (plain file/build work; no browser page). Omitted (the default) the task is a browser task — task type is never auto-detected |
| `--access <preset>` | `agent run` | Access preset for this task's coding tools: `full` (default), `write`, `read-build`, `read`. Omitted, the backend's `browser4.agent.access` applies. Scoped to the task and reset when it ends — see [Permissions](#permissions---access) |
| `--unrestricted` | `agent run` | Run this task with the current OS user's own permissions: `full` preset, external access, network and destructive commands, no protected rails, no OS sandbox, and the shell's command allow-list off too (programs it never knew, a PowerShell cmdlet included, run as written — shapes the shell cannot decompose are handed to the platform shell in every mode). The OS credential stores (`~/.ssh`, `~/.aws`, …) and the commands that would kill or rebuild the backend stay refused. Opt-in per task, audited, inherited by `--resume` and not removable on it — see [agent-access.md](agent-access.md#unrestricted-tasks--agent-run---unrestricted) |
| `--json` | `agent status`, `agent result`, `agent list` | Emit the envelope as JSON instead of the human rendering |
| `--all` | `agent list --clear` | Also untrack tasks that are not finished (they keep running server-side) |
| `--schema <json>` | `extract` | Enforce a JSON output schema for the extraction |
| `--selector <css>` | `summarize` | Scope summarization to elements matching a CSS selector |

### Coding tasks (--coding)

Browser is the product's primary mode, so an agent task is a **browser task by default** — the CLI does not guess whether the task text "looks like" coding. Pass `--coding` only for pure file/build work (read/write files, run Maven, scaffold a module) needing no page:

```bash
browser4-cli agent run "Read pom.xml, fix the failing module build" --coding
```

Coding runs skip the driver health check, search-engine navigation and screenshots, and start with the coding tool core; any task containing a URL or page interaction stays a browser task regardless.

## Errors & Recovery

| Symptom | Recovery |
|----------|---------|
| `agent run` exits non-zero | Check backend is reachable and LLM key is configured |
| `agent result` exits non-zero with `✖ failed (<code>)` | The task really failed. The printed payload carries `errorCode` (`TOKEN_BUDGET`, `NOOP_LIMIT`, `CANCELLED`, `TOOL_ERROR`, `INFRASTRUCTURE`), the workspace, the files it wrote and — when the work can continue — `resume: agent run --resume <id>`. Pass `--allow-failed` to exit 0 while still reading the failed payload |
| `✖ failed (TOKEN_BUDGET)` | Raise the cap for one task (`--token-budget <n>`), the default for the backend (`config set agent.token.budget.total <n>`), or resume with a narrower scope (`--resume <id>`); `errors`/`summary` name the consumed budget |
| `agent run` reports `unexpected positional arguments: [...]` | The task is one argument: quote it (`agent run "the whole task"`). Extra positional words are rejected instead of being appended to the instruction |
| `No agent task found with id '…'` | The backend has no record of that id (cleared, expired, or the backend restarted) — `agent list` shows what is still tracked |
| Task still `running` after minutes | Poll `agent status` — browsing agents routinely take minutes; `processed` shows whether it is still stepping |
| `agent result` says the result carries no data | The agent may have written its deliverable to a file: the same output names the `workspace` it wrote into |
| `⚠ not delivered: …` after typing into `-i` | The task finished (or stopped accepting input) while the line was typed — the text is NOT turned into a task; type it again to start one, or `/cancel` first when you want a different task |
| `agent list` shows a different status than `agent status` | `agent list` refreshes from the backend on every call; if the backend is unreachable it prints a note and shows cached labels |
| Task lost after backend restart | Task ids may not persist; re-submit the task |
| Steps fail with `PERMISSION_DENIED \| code=…` | The task's access preset refuses that call — re-submit with a wider `--access`, have an operator approve the needed effect (`coding.requestAccess` + the REST endpoints), or narrow the task to the routes the preset allows (`coding.permissions` lists them) |
| `extract`/`summarize` blocking too long | Use `agent run` for async execution instead |
| Agent subcommands in batch mode | Not supported — use standalone commands |
