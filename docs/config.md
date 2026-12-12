# LLM Configuration

Browser4 supports multiple LLM providers. Configure **one** provider with its API key, and optionally the model name and base URL.

> ⚠️ Configure **exactly one** provider. When several provider keys are present, only one of
> them is used — see [Which provider is used?](#which-provider-is-used) — and the others are
> silently ignored, which is the most common cause of "my new key has no effect".

## Configuration methods

Properties can be set in two ways (in order of precedence):

1. **Environment variables** — recommended for secrets (API keys)
2. **`application.properties`** — the project's Spring Boot config file

Property names use dots (e.g. `openrouter.api.key`). For environment variables, uppercase and replace dots with underscores: `OPENROUTER_API_KEY`.

```bash
# Linux / macOS — current shell
export DEEPSEEK_API_KEY=sk-xxxxxxxxxxxxxxxxxxxxxxxx

# Windows PowerShell — current session
$env:DEEPSEEK_API_KEY = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"

# Windows PowerShell — persist for newly started processes (restart the backend afterwards)
setx DEEPSEEK_API_KEY "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
```

Inside a `.properties` file always write the dotted form (`deepseek.api.key=sk-...`). An
environment-style line (`DEEPSEEK_API_KEY=sk-...`) is accepted too — the backend rewrites it
to the dotted name at startup — but that rewrite is a compatibility path, not a shell: use the
dotted form in files.

There is no `browser4-cli config set` key for provider credentials: the `config` command covers
CLI defaults (`server`, `timeout`, `proxy`, `session`) and the two agent token limits only.
Set a key through the environment or the properties file.

The backend reads these files at startup, so **restart the backend** after editing
`~/.browser4/config/conf-enabled/application-private.properties`:
`browser4-cli stop`, then any command (e.g. `browser4-cli open <url>`) starts it again with
the new configuration.

`browser4-cli doctor` prints the exact file it will read (`Config file: …`), and
`browser4-cli doctor --fix` writes a **commented template** there — every provider commented
out, so it changes nothing until you uncomment one block and add a real key. The template
ships inside the runtime; the `--fix` step only materializes and enables it, and it never
overwrites a file you already edited. When the file already exists (for example a half-filled
copy from an earlier setup), `--fix` leaves it untouched — edit that file, or move it aside
and re-run `doctor --fix` for a fresh template.

> 🔐 Treat a provider key as a credential: never paste it into a chat, an issue, a commit or a
> shared terminal transcript. `doctor` prints key **names** (`Selected key: DEEPSEEK_API_KEY`),
> never values, and the backend log line reports the key variable the same way — but shell
> history, a saved command or a pasted log can still leak the value itself.

## Which provider is used?

When **more than one** provider key is configured, the first one in Browser4's provider
order wins:

```
openrouter → deepseek → zhipu → moonshot → minimax → volcengine → hunyuan → qianfan →
dashscope(bailian) → openai → anthropic → gemini → groq → together → mistral → xai →
perplexity → fireworks → baichuan → yi → stepfun → (alias keys, e.g. KIMI_API_KEY)
```

> **This order belongs to Browser4, not to `browser4-base`.** It is declared in
> [`browser4-core/browser4-resources/src/main/resources/config/llm/providers.json`](../browser4-core/browser4-resources/src/main/resources/config/llm/providers.json).
> At startup `Browser4ProviderRegistry.install()` materializes that file as
> `<app data>/config/providers.json` and points `llm.provider.config.path` at it, so
> upgrading the base library cannot change which provider a request goes to.
> To use a different registry, set `-Dllm.provider.config.path=/path/to/providers.json`
> (or the `LLM_PROVIDER_CONFIG_PATH` environment variable) — an explicit value always wins.
> The file is a full provider catalog, not just an order: a provider added to the base
> library must be added here too, and a unit test fails when the two catalogs diverge.

### Model-level capabilities (reasoning, vision, protocol)

In addition to provider order, `providers.json` also carries per-provider model capabilities
that Browser4 can use when building LLM requests:

| Field | Meaning | Values |
|---|---|---|
| `defaultModel` | Browser4 未显式指定时的默认模型名 | e.g. `gpt-6.1-sol`, `claude-sonnet-5.5` |
| `defaultBaseUrl` | API 接入端点 | 完整 URL |
| `apiProtocol` | 协议类型，决定请求体结构 | `OPENAI` / `ANTHROPIC` / `GEMINI` |
| `supportVision` | 是否支持图片输入 | `true` / `false` |
| `supportsReasoning` | 默认模型原生支持思考/推理模式 | `true` / `false`（省略 → 交给 API 默认） |
| `defaultReasoningEffort` | 默认思考强度 | `off` / `low` / `medium` / `high`（省略 → API 默认） |
| `reasoningParamName` | 协议层用于控制思考的参数名 | `reasoning_effort`（OpenAI 系）/ `thinking`（Anthropic）/ `thinking_level`（Gemini） |

这些能力字段的真值源是
[`cc-switch` 的 `src/config/piModelCatalog.ts`](https://github.com/platonai/cc-switch)，
`bin/sync-llm-models.py` 每次同步会根据 catalog 的 `reasoning` / `reasoningEffort`
元数据自动填充，无法匹配的 override 模型按命名规律启发式推断（flash/mini → off，
opus/ultra/o-series → high，pro/sonnet/sol → medium）。

> 注：当前 pulsar-common 4.12.0-rc.1 的 `ProviderConfig` 只解析前 5 个字段，新增的
> reasoning 字段会被宽松忽略（Jackson 默认 `@JsonIgnoreProperties(ignoreUnknown = true)`）。
> 它们属于 Browser4 本地扩展，留给 base 库提供 provider-level 参数透传缝后消费。

Consequences worth knowing:

- `openai` sits at position 10: a leftover `OPENAI_API_KEY` **wins over** the keys of
  Groq, Together, Mistral, xAI, Perplexity, Fireworks, Baichuan, Yi and StepFun, while a
  leftover `deepseek.api.key` (still uncommented in the same
  `application-private.properties`, or exported in the backend's environment) **wins over**
  `openai.api.key`, so `openai.base.url` / `openai.model.name` appear to be ignored.
- A key that is set but **empty** (`deepseek.api.key=`) has no value and must never win.
  `browser4-base` 4.11.20+ ignores it; in older Browser4 releases remove or comment the line.
- Two ways to force the provider:
  - `llm.provider.deny.list=deepseek` — the denied provider is skipped during detection
    (works on every version).
  - `llm.provider=openai` — explicit selection, wins over the order above. Available since
    `browser4-base` 4.11.20 (Browser4 4.13.x pins it); in older Browser4 releases it is only
    consulted when no provider key is configured at all.

`browser4-cli doctor` reports what the backend will actually do:

```
-- LLM Status --
  ✓ LLM is configured.
  Configured keys: DEEPSEEK_API_KEY (configuration file), OPENAI_API_KEY (environment variable)
  Config file: ~/.browser4/config/conf-enabled/application-private.properties
  Selected key: DEEPSEEK_API_KEY (first in the priority list)
  Active model: deepseek-flash (OpenAiChatModel)
  Source: configuration file
  ⚠  Several LLM providers are configured: ...
```

When nothing is configured yet, the same line names the file to create and how:

```
-- LLM Status --
  LLM is not configured, you can only use non-LLM commands. …
  Config file: ~/.browser4/config/conf-enabled/application-private.properties (not present — 'browser4-cli doctor --fix' writes a commented template)
```

`Selected key` + `Active model` are the authoritative answer to "where do my requests go?".
The backend log line `Using LLM provider | provider=… model=… baseUrl=… apiKey=<key name>`
carries the same information (see `browser4-cli doctor --verbose`). It reports the name of the
winning key variable (e.g. `apiKey=DEEPSEEK_API_KEY`), never the secret value.

## Providers

### OpenRouter (default)

```properties
openrouter.api.key=sk-or-v1-...
openrouter.model.name=openai/gpt-6.1-sol
openrouter.base.url=https://openrouter.ai/api/v1/  # optional
```

| Env var                 | Property                | Default |
|-------------------------|-------------------------|---|
| `OPENROUTER_API_KEY`    | `openrouter.api.key`    | — |
| `OPENROUTER_MODEL_NAME` | `openrouter.model.name` | `openai/gpt-6.1-sol` |
| `OPENROUTER_BASE_URL`   | `openrouter.base.url`   | `https://openrouter.ai/api/v1` |

OpenRouter gives access to many models through one API. `model.name` defaults to a reasonable choice; override it to use any model available on OpenRouter (e.g. `anthropic/claude-sonnet-5.5`).

### DeepSeek

```properties
deepseek.api.key=sk-...
deepseek.model.name=deepseek-flash
```

| Env var               | Property              | Default |
|-----------------------|-----------------------|---|
| `DEEPSEEK_API_KEY`    | `deepseek.api.key`    | — |
| `DEEPSEEK_MODEL_NAME` | `deepseek.model.name` | `deepseek-flash` |
| `DEEPSEEK_BASE_URL`   | `deepseek.base.url`   | `https://api.deepseek.com/v1` |


Uses DeepSeek's official API. Model defaults to DeepSeek's latest.

### OpenAI / OpenAI-compatible

```properties
openai.api.key=sk-...
openai.model.name=gpt-6.1-sol
openai.base.url=https://api.openai.com/v1       # optional
```

| Env var | Property | Default |
|---|---|---|
| `OPENAI_API_KEY` | `openai.api.key` | — |
| `OPENAI_MODEL_NAME` | `openai.model.name` | `gpt-6.1-sol` |
| `OPENAI_BASE_URL` | `openai.base.url` | `https://api.openai.com/v1` |

Works with any OpenAI-compatible API by changing `base.url`. For example, Aliyun Qwen (DashScope):

```properties
openai.api.key=sk-...
openai.model.name=qwen-plus
openai.base.url=https://dashscope.aliyuncs.com/compatible-mode/v1
```

> 💡 `openai.*` is the generic "any OpenAI-compatible endpoint" slot (DeepInfra, vLLM,
> LM Studio, DashScope, ...). Because it sits near the end of the detection order, remove or
> deny every other provider key — see [Which provider is used?](#which-provider-is-used).

### Volcengine (ByteDance)

```properties
volcengine.api.key=...
volcengine.model.name=doubao-seed-2-1-pro-260915
volcengine.base.url=https://ark.cn-beijing.volces.com/api/v3  # optional
```

Windows (PowerShell)
```powershell
$env:BROWSER_PROFILE_MODE = "SYSTEM_DEFAULT"
```

For high-performance parallel crawling:

Linux/MacOS
```bash
export PROXY_ROTATION_URL=https://your-proxy-provider.com/rotation-endpoint
export BROWSER_PROFILE_MODE=SEQUENTIAL
export BROWSER_CONTEXT_NUMBER=2
export BROWSER_MAX_OPEN_TABS=8
export BROWSER_DISPLAY_MODE=HEADLESS
```

Windows (PowerShell)
```powershell
$env:PROXY_ROTATION_URL = "https://your-proxy-provider.com/rotation-endpoint"
$env:BROWSER_PROFILE_MODE = "SEQUENTIAL"
$env:BROWSER_CONTEXT_NUMBER = 2
$env:BROWSER_MAX_OPEN_TABS = 8
$env:BROWSER_DISPLAY_MODE = "HEADLESS"
```

### Anthropic Claude

```properties
anthropic.api.key=sk-ant-...
anthropic.model.name=claude-sonnet-5.5
```

Uses the native Anthropic Messages protocol (not OpenAI-compatible). Default model: `claude-sonnet-5.5`.

### Google Gemini

```properties
google.generative.ai.api.key=your-key   # primary key name
# gemini.api.key=your-key               # alias
# google.api.key=your-key               # alias
gemini.model.name=gemini-3.8-flash
```

Uses the native Gemini protocol (not OpenAI-compatible). Default model: `gemini-3.8-flash`.

### xAI / Grok

```properties
xai.api.key=your-key
xai.model.name=grok-4.5
xai.base.url=https://api.x.ai/v1        # optional
```

### Groq

```properties
groq.api.key=your-key
groq.model.name=openai/gpt-oss-120b
groq.base.url=https://api.groq.com/openai/v1   # optional
```

### Together AI

```properties
together.api.key=your-key
together.model.name=Qwen/Qwen3.7-Max
together.base.url=https://api.together.xyz/v1  # optional
```

### Mistral

```properties
mistral.api.key=your-key
mistral.model.name=mistral-large-4
mistral.base.url=https://api.mistral.ai/v1     # optional
```

### Fireworks AI

```properties
fireworks.api.key=your-key
fireworks.model.name=accounts/fireworks/models/glm-5p3
```

### Perplexity

```properties
perplexity.api.key=your-key
perplexity.model.name=sonar
perplexity.base.url=https://api.perplexity.ai   # optional
```

### Baichuan (百川智能)

```properties
baichuan.api.key=your-key
baichuan.model.name=Baichuan4
baichuan.base.url=https://api.baichuan-ai.com/v1   # optional
```

### 01.AI / Yi (零一万物)

```properties
lingyi.api.key=your-key
# yi.api.key=your-key               # alias for lingyi
lingyi.model.name=yi-large
lingyi.base.url=https://api.lingyiwanwu.com/v1   # optional
```

### Alibaba DashScope / Qwen (阿里云-百炼)

```properties
dashscope.api.key=sk-...
dashscope.model.name=qwen3.8-max
dashscope.base.url=https://dashscope.aliyuncs.com/compatible-mode/v1   # optional
```

### Zhipu AI / GLM (智谱AI)

```properties
zhipu.api.key=your-key
zhipu.model.name=glm-5.3
zhipu.base.url=https://open.bigmodel.cn/api/paas/v4/   # optional
```

### Moonshot / Kimi (月之暗面)

```properties
moonshot.api.key=your-key
# kimi.api.key=your-key              # alias for moonshot
moonshot.model.name=kimi-k3.1-pro
moonshot.base.url=https://api.moonshot.cn/v1   # optional
```

### MiniMax / Hailuo (稀宇科技)

```properties
minimax.api.key=your-key
minimax.model.name=minimax-m3.1-flash
```

Uses the Anthropic Messages protocol (not OpenAI-compatible).

### StepFun (阶跃星辰)

```properties
stepfun.api.key=your-key
stepfun.model.name=step-3.7-flash
stepfun.base.url=https://api.stepfun.com/v1   # optional
```

### Tencent Hunyuan (腾讯混元)

```properties
hunyuan.api.key=your-key
# tencent.api.key=your-key           # alias for hunyuan
hunyuan.model.name=hy3
hunyuan.base.url=https://api.lkeap.cloud.tencent.com/v1   # optional
```

### Baidu Qianfan / Ernie (百度千帆/文心)

```properties
qianfan.api.key=your-key
# baidu.api.key=your-key             # alias for qianfan
qianfan.model.name=deepseek-v4-flash
qianfan.base.url=https://qianfan.baidubce.com/v2   # optional
```

#### ☕ Example – JVM Arguments

Set configuration via command-line JVM args:

```
-D"openrouter.api.key=sk-yourllmproviderapikey"
```

---

### 🐳 Docker Configuration

For Docker deployments, use environment variables in the `docker run` command.

**Linux/macOS:**

```bash
docker run -d -p 18182:18182 \
  -e OPENROUTER_API_KEY=${OPENROUTER_API_KEY} \
  -e PROXY_ROTATION_URL=https://your-proxy-provider.com/rotation-endpoint \
  -e BROWSER_PROFILE_MODE=SEQUENTIAL \
  -e BROWSER_CONTEXT_NUMBER=2 \
  -e BROWSER_MAX_OPEN_TABS=8 \
  -e BROWSER_DISPLAY_MODE=HEADLESS \
  galaxyeye88/browser4:latest
```

**Windows (PowerShell):**

```powershell
docker run -d -p 18182:18182 `
  -e OPENROUTER_API_KEY=$env:OPENROUTER_API_KEY `
  -e PROXY_ROTATION_URL=https://your-proxy-provider.com/rotation-endpoint `
  -e BROWSER_PROFILE_MODE=SEQUENTIAL `
  -e BROWSER_CONTEXT_NUMBER=2 `
  -e BROWSER_MAX_OPEN_TABS=8 `
  -e BROWSER_DISPLAY_MODE=HEADLESS `
  galaxyeye88/browser4:latest
```

> ⚠️ **Note**: Docker users may need to warm up the before crawling to avoid bot detection,
> for example, visit the home page and open some arbitrary pages.

---

## ⚙️ Common Configuration Options

* **`openrouter.api.key`**
  Your OpenRouter API key. Check the [Providers section](#providers) above for all supported LLM providers.

- **`browser.profile.mode`** (`DEFAULT` | `SYSTEM_DEFAULT` | `PROTOTYPE` | `SEQUENTIAL` | `TEMPORARY`)
  Defines how the user data directory is assigned for each browser instance.

  - `DEFAULT`: Uses the default Browser4-managed user data directory.
  - `SYSTEM_DEFAULT` ⚠️ **[Deprecated]**: Uses the system's default browser profile (e.g., your personal Chrome/Edge profile).
    - Not supported by Chrome ≥ 143 (see [Browser4 issue #162](https://github.com/platonai/Browser4/issues/162)). To reuse system browser state, use `attach` + `state-save`/`state-load` instead — see [browser-state-import.md](../skills/browser4-cli/references/browser-state-import.md).
  - `PROTOTYPE` **[Advanced]**: Uses a predefined prototype user data directory.
    - All `SEQUENTIAL` and `TEMPORARY` modes inherit from this prototype.
  - `SEQUENTIAL` **[Advanced]**: Selects a user data directory from a managed pool to enable sequential isolation.
  - `TEMPORARY` **[Advanced]**: Generates a new, isolated user data directory for each browser instance.
  - **Named sessions** (`open --name <n>` / `--sessionId <id>`): the backend binds a **dedicated profile directory** keyed by the stable session id (`~/.browser4/context/groups/named/PULSAR_CHROME/cx.<sessionUuid>`), so reopening the session always restores the same cookies / login state instead of rotating through the `SEQUENTIAL` pool. An explicit `TEMPORARY` request on a named session is honored as-is.

* **`proxy.rotation.url`**
  [**Advanced**] Only for `SEQUENTIAL` and `TEMPORARY` modes.
  Defines the URL provided by your proxy service.
  Each time the rotation URL is accessed, it should return a response containing one or more fresh proxy IPs.
  Ask your proxy provider for such a URL.
  For a single fixed proxy, proxy authentication, the response formats and the verification steps, see **[ip-proxy.md](ip-proxy.md)** ([中文](ip-proxy.zh.md)).

* **`browser.context.number`** *(default: 2)*
  [**Advanced**] Only for `SEQUENTIAL` and `TEMPORARY` modes.
  Number of browser contexts (isolated, incognito-like sessions).
  Each context has its own cookies, local storage, and cache.

  > For `DEFAULT`, `SYSTEM_DEFAULT`, and `PROTOTYPE` browser contexts, this value is **1**.

* **`browser.max.open.tabs`** *(default: 8; env var `BROWSER_MAX_OPEN_TABS`)*
  Maximum number of tabs per browser instance.

  > For `DEFAULT`, `SYSTEM_DEFAULT`, and `PROTOTYPE` browser contexts, there is **no limit**.

* **`browser.navigation.settle.ms`** *(default: `1000`; env var `BROWSER4_NAVIGATION_SETTLE_MS`)*
  Ceiling on the post-navigation wait applied after `goto`, `open <url>`, `reload`, history
  moves and interactions that navigate (a click that loads a new page).
  The driver samples the page (readyState, element count, resource count) and returns as soon
  as two consecutive samples match, so a normal page settles well under the budget; the value
  only caps pages that never go quiet (async rendering, polling dashboards). `0` disables the
  wait entirely, and the JVM property wins over the environment variable.

  ```bash
  # backend started by the CLI
  BROWSER4_SERVER_OPTS="-Dbrowser.navigation.settle.ms=3000" browser4-cli open
  ```

  > This is a settle budget, not a content wait: a lazy-loading SPA can still render after it.
  > Follow with `wait "<css>"` (or `eval --wait-selector`) for the element that carries the result.

* **`mcp.http.enabled`** *(default: `false`)*
  Opt-in **MCP-over-HTTP** endpoint (`POST /mcp`, default port `8088`, standard Streamable HTTP) for MCP clients such as Claude Desktop or Cursor. The CLI does **not** need it — it talks to the REST dispatcher on `server.port`.

  It stays off by default because enabling it binds a second endpoint **and eagerly acquires an agent session when the backend starts**. That acquisition no longer launches a browser — browser launch is lazy and happens on the first tool call that needs a page — but it still costs a session and its tool manager on every start, so enable it only when an MCP-over-HTTP client is actually configured:

  ```bash
  # bundle / standalone backend
  java -Dmcp.http.enabled=true -Dmcp.http.port=8088 -jar Browser4.jar

  # backend started by the CLI
  BROWSER4_SERVER_OPTS="-Dmcp.http.enabled=true" browser4-cli open
  ```

  Related keys: `mcp.http.port` (default `8088`), `mcp.http.host` (default `0.0.0.0`), `mcp.http.headless` (default `false`), `mcp.http.allowedHosts`, `mcp.http.dnsRebindingProtection`.

### Storage: Data directory relocation (4.17+)

Browser4 persists Chrome profiles, WebDB/H2, crawl checkpoints, agent task
logs, knowledge store and rolling logs under a single root — `~/.browser4/`
by default.  Every path is resolved by `DataDirResolver`.  Set one of these
JVM properties to move all or part of the tree onto a different disk.

**Property priority** (first set wins):

1. **`browser4.data.root`** — **canonical root** (4.17). The value IS the root.
2. `app.data.dir` — legacy AppContext root.
3. `browser4.data.dir` — legacy scheme, treated as the **parent** of `.browser4/`.
4. Default: `~/.browser4`.

```bash
# Move EVERYTHING onto another disk (most common)
BROWSER4_SERVER_OPTS="-Dbrowser4.data.root=D:/Browser4-Data"

# Move ONE subsystem independently
BROWSER4_SERVER_OPTS="-Dbrowser4.data.crawl.dir=E:/BigDisk/crawl"

# The CLI offers `relocate data` — the recommended end-to-end way to move
# existing data (stops backend, platform-native copy with resume support,
# persists env var, optional source deletion with safety gates).
# Uses robocopy on Windows, rsync on Linux/macOS.
browser4-cli relocate data --target D:/Browser4-Data --env-user
```

Per-subsystem overrides (all optional, default to `<root>/data/<name>` or
`<root>/<name>`):

| Property | What it relocates | Default derived path |
|---|---|---|
| `browser4.data.crawl.dir` | Crawl tasks + checkpoints | `<root>/data/crawl/` |
| `browser4.data.agent.dir` | Agent tasks + event logs | `<root>/data/agent/` |
| `browser4.data.swarm.dir` | Swarm responses | `<root>/data/swarm/` |
| `browser4.data.knowledge.dir` | Knowledge store PEM | `<root>/knowledge/` |
| `browser4.data.logs.dir` | Rolling logs | `<root>/logs/` |

Use `browser4-cli doctor` (default output) to see every subsystem's resolved
location and the effective property that won the priority chain.

* **`browser.display.mode`** (`GUI` | `HEADLESS` | `SUPERVISED`)
  Controls how the browser is displayed:

    * `GUI`: Launches a visible browser window.
    * `HEADLESS`: Runs without a graphical window.
    * `SUPERVISED`: Linux-only; wraps the browser launch in an external supervisor process — in practice an Xvfb-based program such as `xvfb-run`, to simulate a GUI without a display.
      The supervisor must be configured: set `browser.launch.supervisor.process` (and optionally `browser.launch.supervisor.process.args`), e.g.
      `browser.launch.supervisor.process=xvfb-run`. Without a configured — and locatable — supervisor the mode has no effect (Chrome is launched normally), and it does **not** imply headless.

  > **Session-level override wins:** when a session is created with an explicit
  > display mode (e.g. `open --headed` / `open --headless` sets the `headed`
  > capability, or an explicit `displayMode` capability), the session's choice
  > is honored by the browser launch — see
  > `AbstractPulsarSession.createBoundDriver`. The server-level default above
  > only applies to sessions created without a display preference.

* **`browser.enabled`** *(default: `true`)*
  Enables the built-in `browser4-browser` runtime plugin wiring.
  Set `browser.enabled=false` to disable browser runtime beans.

* **`browser.stealth.enabled`** *(default: `true`)*
  Master switch for Browser4's anti-detection stealth injection.
  Set to `false` to disable **all** Browser4 stealth in one place: the page-world
  `js/stealth.js` payload is no longer registered on new documents, and the headless
  `HeadlessChrome` user-agent reduction is skipped (the browser keeps its native UA).
  Human-like input behaviour (trusted CDP clicks, mouse-move segmentation, typing
  jitter) is **not** affected — only the stealth/fingerprint evasions are.

  Intended for sessions driven through a fingerprint browser (`attach --cdp` to an
  anti-detect browser, …): let the fingerprint browser own the fingerprint instead of
  stacking Browser4's evasions on top. Server-wide only — set in
  `application.properties` / `application-private.properties` or pass
  `-Dbrowser.stealth.enabled=false` when starting the backend.

  **The `ego-lite` channel (`open --channel ego-lite`) skips this layer automatically.**
  ego lite is a fingerprint browser that owns its own anti-detection behaviour, so no
  page-world payload is registered and its user agent is left untouched regardless of
  this switch — nothing needs to be configured for that case.

### Browser channels

Browser4 drives any Chromium-kernel browser through CDP. Which browser a session picks
is controlled by `browser.channel` on the session capability. The built-in resolvers
already wire Chrome, ego lite, Brave and CloakBrowser in code; every other Chromium
variant (Edge, Vivaldi, custom builds) is enabled purely through configuration, no
Kotlin code or rebuild is required.

* **`browser.channels`** *(default: not set = fall back to built-in Chrome + ego lite)*
  Comma-separated list of channel names to declare. Each entry must have a matching
  `browser.channel.<name>.*` config block below (at least `.aliases`).
  Example: `browser.channels=chrome, edge, brave, ego-lite`

* **`browser.channel.<name>.aliases`** *(required when `<name>` is in `browser.channels`)*
  Comma-separated channel aliases (matched case-insensitively). CLI `--channel` values
  resolve against this list. The first alias typically equals `<name>` itself.

* **`browser.channel.<name>.stealth.injectable`** *(default: `true`)*
  Whether Browser4's stealth layer (page-world `stealth.js` + launch-time UA rewrite)
  applies to this browser. Fingerprint browsers that own their own anti-detection
  behaviour should set `false`. Built-in examples: Chrome = `true`, ego lite = `false`.

* **`browser.channel.<name>.binary.path`** *(default: empty)*
  Explicit path to the browser executable, highest priority. Supports `${VAR}`
  placeholders resolved from config → JVM system property → environment variable,
  plus `${VAR:-default}` fallback syntax. Empty means "let the default lookup handle it"
  (Chrome = `Browsers.searchChromeBinary()`; other browsers fall through to
  `binary.install-dirs`).

* **`browser.channel.<name>.binary.install-dirs`** *(default: empty)*
  Comma-separated list of candidate install paths, evaluated in order. Supports the
  same `${VAR}` placeholder expansion. Example (Windows):
  ```
  browser.channel.edge.binary.install-dirs=${ProgramFiles}\Microsoft\Edge\Application\msedge.exe, ${LOCALAPPDATA}\Microsoft\Edge\Application\msedge.exe
  ```

* **`browser.channel.<name>.post-launch.action`** *(default: `none`)*
  Optional profile-hardening hook run once before the browser process starts.
  Supported values:
  - `none` — no hook (Chrome, Edge, Brave default)
  - `webrtc_policy` — writes `webrtc.ip_handling_policy` to `Default/Preferences`,
    controlled by `browser.channel.<name>.post-launch.webrtc.policy`
  - `write_json_key` — generic JSON key/value write, controlled by
    `browser.channel.<name>.post-launch.json-path` and `.json-value`

* **`browser.channel.<name>.post-launch.webrtc.policy`** *(only used with `action=webrtc_policy`)*
  WebRTC IP handling policy string. Defaults to `disable_non_proxied_udp` if unset.

* **`browser.channel.<name>.post-launch.json-path`** / **`.json-value`** *(only used with `action=write_json_key`)*
  Arbitrary dotted JSON path (e.g. `profile.default_content_setting_values.notifications`)
  and value to write into `Default/Preferences`. Existing keys are never overwritten —
  only absent keys are filled in.

* **`cloakbrowser.path`** *(default: auto-discovered)*
  Explicit path to the CloakBrowser executable used by the built-in `cloakbrowser`
  channel (`open --channel cloakbrowser`). When unset the resolver tries
  `CLOAKBROWSER_BINARY_PATH`, then the newest `chromium-<version>` directory under
  `CLOAKBROWSER_HOME` (default `~/.cloakbrowser`). The binary is CloakHQ-proprietary:
  Browser4 never downloads or redistributes it, and newer releases need
  `CLOAKBROWSER_LICENSE_KEY` in the backend's own environment. A missing binary fails
  the launch loudly instead of falling back to system Chrome.

All placeholders resolve in the order: config value → JVM `-Dproperty` → environment
variable (both `NAME` and `name` are tried, on Windows env vars are case-insensitive).

Complete example (see the commented block at the top of `application.properties` for
the full cross-platform reference):

```properties
browser.channels=chrome, edge, brave, ego-lite

browser.channel.edge.aliases=edge, msedge, microsoft-edge
browser.channel.edge.stealth.injectable=true
browser.channel.edge.binary.install-dirs=${ProgramFiles}\Microsoft\Edge\Application\msedge.exe, ${LOCALAPPDATA}\Microsoft\Edge\Application\msedge.exe
browser.channel.edge.post-launch.action=none

browser.channel.ego-lite.aliases=ego-lite, egolite, ego lite, ego
browser.channel.ego-lite.stealth.injectable=false
browser.channel.ego-lite.binary.path=${ego.path}
browser.channel.ego-lite.binary.install-dirs=${ProgramFiles}\Citro Labs\ego lite\Application\ego.exe, ${LOCALAPPDATA}\Citro Labs\ego lite\Application\ego.exe
browser.channel.ego-lite.post-launch.action=webrtc_policy
browser.channel.ego-lite.post-launch.webrtc.policy=disable_non_proxied_udp
```

* **Lazy browser launch (session behaviour, no key to set)**
  Creating a session — including the agent session created for `agent run`, `open`
  or `chat` — does **not** launch a browser. The browser is started by the first
  page tool that actually needs one (`tab.*`, page-bound plugin tools, a `b4.run`
  navigation that has no attached browser). A task that never asks for a page
  (`agent run --coding`, a `b4.*` task driving an already-attached browser) runs
  with no browser process at all.

  Sessions **attached** to an external browser (`attach --cdp`, `attach --extension`)
  carry `browser.launch.policy=attached` and never launch a browser of their own:
  while the attached browser is not connected, a page tool fails with an actionable
  error instead of silently starting a second Chrome. Re-attach to recover.

* **`browser.behavior.stealth.provider`** / **`browser.behavior.humanization.provider`** *(default: empty = highest priority)*
  Selects which installed browser-behavior module handles **stealth** (launch hardening,
  document-start scripts, CDP emulation) and **interaction humanization** (pointer trajectory,
  click jitter, button-hold and typing pace), by provider id (case-insensitive).

  Browser4 ships the current behavior as the default (community) implementation in
  `browser4-behavior-default` (ids: `default`). A professional or custom edition is a separate
  module that implements the same SPI with its own id and a higher `priority`; installing it as
  the only behavior module (excluding the default one) needs no configuration at all. The
  optional `browser4-behavior-ghostcursor` module adds the id `ghostcursor` (ghost-cursor
  trajectory model) at `priority = 0`, so it is only selected when pinned here.

  ```properties
  browser.behavior.stealth.provider=
  browser.behavior.humanization.provider=
  ```

  An unknown id is not fatal: the highest-priority installed provider is used and one warning
  names the configured and the effective id. The active implementation is logged once at first
  use (`Browser behavior: stealth=default [default], humanization=default [default]`).
  See [Browser behavior modules](browser-behavior-modules.md).

* **`browser.behavior.humanization.idle.enabled`** *(default: `false`)*
  Whether the driver may drift the pointer on its own after a period without input. Only has an
  effect when the active humanizer plans idles (`InteractionHumanizer.idleMove`; the `ghostcursor`
  provider does, the community default returns `null`). Off by default: a pointer that moves
  without a command is observable behaviour.

* **`browser.behavior.humanization.idle.threshold.ms`** *(default: `3000`)*
  How long the session must go without any input before the first idle drift. The idle clock is
  reset by every pointer, wheel, key and drag entry point, and the driver re-checks it every 500 ms.

  ```properties
  browser.behavior.humanization.idle.enabled=false
  browser.behavior.humanization.idle.threshold.ms=3000
  ```

* **`crawl.autoResume`** *(default: `false`)*
  Whether a crawl that was **running when the backend process died** is resumed
  automatically at startup, from its checkpoint.

  - `false` (default): such a task is reported as `Interrupted` and waits for an
    explicit `browser4-cli crawl resume <task-id>`. A restart is not consent to keep
    hitting third-party sites, so nothing is fetched until someone asks.
  - `true`: every interrupted task is continued at startup — already-fetched URLs are
    not requested again, the URLs that were in flight and the discovered frontier are
    fetched, and the result is merged with per-row provenance.

  Checkpoints live in `~/.browser4/data/crawl/checkpoints/<taskId>.json` (override the
  root with `browser4.data.dir`), survive the task store's LRU and TTL, and are
  discarded by `crawl clear --all`. See
  [Crawl checkpoint & resume](crawl-checkpoint-resume.md).

* **`crawl.maxRunningTasks`** *(default: `64`)*
  How many crawl tasks may be **running at once**. The rate limiter bounds how fast
  tasks are submitted, not how many pile up: every accepted submission starts its
  own worker and holds a browser budget, a checkpoint and a row log until it
  finishes. Once this bound is reached the next `crawl.submit` / `crawl.resume` is
  refused **before anything is created**, so nothing is left behind and the same
  call can be retried once a task finishes or is cancelled.

  - MCP channels answer `RATE_LIMITED` with the bound and the wait in the message
    (the same code a throttled call gets).
  - `/api/crawl` answers `429 Too Many Requests` with `retryAfterMs`.
  - `0` or a negative value disables the bound. The default sits far above a
    normal crawl fleet; lower it only when the deployment must cap concurrency.

* **`knowledge.dir`** *(JVM system property; default: `knowledge`)*
  Root of the progressive experience memory (PEM) store: the `traces/`, `experience/` and
  `facts/` YAML trees live under it (see [experience-memory.md](experience-memory.md#storage-layout)).
  A relative path resolves against the backend process's working directory.
  The engine's agent-memory L1 layer reads the same property, so one setting keeps explicit
  `experience save|query|list|deep-learn` calls and the engine's automatic deposits in **one**
  knowledge base instead of two — and lets several backends (or a test harness) avoid sharing a store.

  Because it is a JVM system property rather than an `application.properties` key, pass it on the
  command line:

  ```bash
  # Backend started by the CLI (the CLI forwards BROWSER4_SERVER_OPTS to the JVM)
  BROWSER4_SERVER_OPTS="-Dknowledge.dir=/var/lib/browser4/knowledge" browser4-cli open

  # Backend started by you
  java -Dknowledge.dir=/var/lib/browser4/knowledge -jar Browser4.jar
  ```

* **`browser4.agent.sandbox`** *(JVM system property; default: platform-dependent, see below)*
  OS-level sandbox for `coding.shell`, `coding.runCode` and — on the backends that can execute them
  (see the table) — the **file mutations** (`coding.write`/`append`/`replace`/`editLines`/`delete`/
  `mkdir`/`copy`/`move`/`revert`, each performed by a child inside the boundary). This is the
  enforcement boundary; the access preset and the string checks above decide what the model may
  *spell*, the sandbox decides what a process may actually *reach*.

  | Value | Meaning |
  |---|---|
  | `off` | no OS sandbox; the preset and string checks alone apply |
  | `windows-low-il` | Windows, **no account and no administrator**: commands and file mutations run with a restricted, Low-integrity token. Writes are confined to the workspace and the build caches (their labels are lowered to Low); reads keep the user's rights, and the credential stores are labelled Medium + `NO_READ_UP` so the child cannot read them. Does **not** restrict the network. |
  | `windows-acl` | Windows: runs commands as the low-privilege sandbox account with an ACL matrix (workspace and mirrors `M`, toolchain roots `RX`, the user profile denied folder-only). The strongest option, but the account and its credential must be provisioned by an administrator out of band. File mutations stay in the backend process (policy layer only). |
  | `windows-appcontainer` | Windows, **no account and no administrator** (a per-user container profile): commands and file mutations run inside an AppContainer with the workspace as its only granted tree, the user profile unreachable, and **no network** (no `internetClient` capability). Opt-in for the browse chain with `-Dbrowser4.agent.sandbox.browse=on`, or select it outright — `browser4-cli` lives under the user profile, which a container cannot read |
  | `bwrap` / `container` / `nsjail` / `sandbox-exec` | accepted ids whose backends arrive with P2 — selecting one now is a hard failure, not a silent fallback |

  Defaults: a **fresh** Windows installation starts with `windows-acl` (the shipped default), and an
  **existing** installation is **upgraded once** to the platform backend. Its historical `off` was the automatic default for
  installations that predate the boundary, not a decision — and with `off` the string layer is the
  only boundary (2026-11-16 review of agent run `966a5f2e`: `python -c`, `powershell -File` and
  `%VAR%` expansions left the workspace while every refusal still claimed "the OS sandbox enforces
  the boundary").

  `windows-low-il` is the recommended backend for **coding-only** installations: it needs no
  account, no credential and no administrator, and it confines writes plus credential reads. It is
  not the global default yet because it is a per-mode backend — before the `AgentMode` wiring lands,
  it would also confine browse tasks, whose `b4` CLI legitimately writes `~/.browser4` state. Set it
  explicitly with `-Dbrowser4.agent.sandbox=windows-low-il`.

  The upgrade is **gated on the backend being ready** (for `windows-acl`: the account and its
  credential must already be provisioned; for `windows-low-il`: a restricted Low-integrity token can
  be built). A backend that cannot provision stays `off` — switching it on would fail every command
  instead of protecting it — and the start logs `sandbox boundary NOT enforced: …` naming the missing
  piece. Nothing is pinned in that case, so the next start re-probes and upgrades as soon as the
  machine can support it.

  The first successful start records the decision in
  `<browser4.data.dir or ~>/.browser4/sandbox-default` as `v2:<id>`, so later starts replay it
  instead of re-deriving it; `v2:off` is therefore an operator decision and is never upgraded again.
  An explicit `-Dbrowser4.agent.sandbox=<id>` always wins, is not persisted, and blanks count as
  unset. `off` is also the one-command rollback — pass it explicitly, or persist `v2:off` in the
  marker. Linux/macOS stay `off` until P2 ships a backend.

  Per-mode selection: `agent run --coding` picks its backend from the coding chain
  (`windows-low-il` → `windows-acl`), so a coding task gets real write confinement even when the
  installation default is `off`. Browse tasks never fall through to the coding backend — an
  integrity level confines writes but not reads — so they keep the installation default until the
  AppContainer backend lands. An explicit `-Dbrowser4.agent.sandbox` still beats both.
  `coding.permissions` prints the backend, the mode's goals, whether the network is refused, and
  which channels the OS boundary actually covers. The covered/uncovered lists are generated from the
  backend's declared capabilities, not written by hand: `coding.shell`/`runCode`/`mvnBuild`, skill
  scripts and `b4.run` are inside it, the file mutations join them on `windows-low-il` and
  `windows-appcontainer`, and the read/search tools plus the language servers never do (reads are the
  operator's own rights by design in coding mode). On `windows-appcontainer`, `b4.run` is reported as
  **not** covered: `browser4-cli` lives under the user profile and talks to the backend over
  `127.0.0.1`, neither of which a capability-less container can reach, so that channel keeps its
  historical launch in the backend process instead of failing inside the container. A sandboxed
  `b4.run` keeps the CLI state inside the workspace (`BROWSER4_CLI_STATE_DIR`).
  Sandboxed children join a job object, so they are terminated with the backend instead of leaking.
  A file mutation that the boundary cannot start is a refused tool call
  (`Error: Failed to write …`), never an in-process write: the seam has no unconfined fallback.

  Failure semantics: a missing account or credential, a failed ACL application, a failed label or
  write probe, a workspace without `WRITE_OWNER` (an integrity label cannot be lowered there), an
  unknown id, or a known-but-unimplemented id **stops the task** with
  `SandboxUnavailableException` — the sandbox never falls back to an unwrapped launch. A denial
  inside a working sandbox is translated for the model as
  `PERMISSION_DENIED | code=SANDBOX_DENIED | tool=… | detail=… | hint=… | needed=…`; the raw OS
  evidence goes to the log only. When the sandbox is `off`, a plain `Access is denied` stays an
  ordinary OS error.

  The same holds for the file writes the boundary executes (`windows-low-il`,
  `windows-appcontainer`): if the child that performs them cannot start — a policy that disables
  `powershell.exe`, a workspace the label cannot be lowered on — the file tool returns
  `Error: Failed to write …: the OS sandbox '<id>' could not start …` instead of writing from the
  backend process. Fix the cause, choose a backend that can run the writes (`windows-acl`, whose file
  tools stay in-process), or roll the boundary back to `off` explicitly.

  Repair steps for the workspace-without-`WRITE_OWNER` case — the exact symptom strings, the two minimal
  `icacls` grants (neither needs elevation when you own the directory), and the four-step verification —
  are in [agent-permissions.md](agent-permissions.md) §10「故障排查」.

  ```bash
  # First start on Windows (fresh install): defaults to windows-acl.
  # Pin a backend explicitly, or roll back to unsandboxed execution:
  BROWSER4_SERVER_OPTS="-Dbrowser4.agent.sandbox=windows-acl" browser4-cli open
  BROWSER4_SERVER_OPTS="-Dbrowser4.agent.sandbox=off" browser4-cli open
  ```

  `browser4.agent.sandbox.account` *(default: `browser4-agent`)* names the Windows account. It is
  not created automatically; the password is read from Credential Manager (`browser4:<account>`)
  or, failing that, from the DPAPI-protected file
  `%LOCALAPPDATA%\browser4\sandbox\agent.cred`. Any gap here is a hard failure, by design.

* **`browser4.agent.access`** *(JVM system property; default: `full`)*
  Server-wide access preset for the built-in agent's `coding.*` tools. One task can override it
  with `browser4-cli agent run … --access <preset>`.

  | Preset | Read workspace | Write files | Project build (`mvnBuild`/`verify`) | Shell / arbitrary code |
  |---|---|---|---|---|
  | `full` | ✓ | ✓ | ✓ | ✓ |
  | `write` | ✓ | ✓ | ✓ | ✗ |
  | `read-build` | ✓ | ✗ | ✓ | ✗ |
  | `read` | ✓ | ✗ | ✗ | ✗ |

  Each preset is enforced at the file-system, shell, tool-registry and MCP entry points, so a
  denied method cannot be reached by exposing it or by calling it directly. Refusals carry
  `PERMISSION_DENIED | code=… | tool=… | detail=… | hint=…`; `coding.permissions` prints the active
  policy. An unknown value is logged and falls back to `full`.

  `read-build` **runs the repository's own build**, which executes project code (Maven plugins,
  npm scripts) — it is a guard against mistakes and accidental disclosure, not a sandbox against
  malicious code. Use a container or VM for that.

  Related properties (all JVM system properties, set the same way):

  - `browser4.agent.access.unattended` *(default: unset — `full` with network allowed)* — the
    preset derived for a task that nobody can answer approvals for (no TTY: a script, a CI job,
    a submitted task). `full` / `write` / `read-build` / `read` derive that preset with outbound
    network allowed; `deny` leaves no workspace power at all (every `coding.*` / `skill.*` method
    refused, network off, browsing still available). The derived default is audited once as
    `ACCESS_APPROVED(source=default)`. An explicit `--access` always wins; a watched `agent run -i`
    on a TTY keeps `browser4.agent.access`. Widening a refused effect is the operator's call, not
    an automatic ceiling: the agent files `coding.requestAccess` and an operator approves it
    (see [agent-access.md](../skills/browser4-cli/references/agent-access.md)). An unknown value is
    logged (once) and leaves the derived default at `full`. How the presets are enforced internally —
    the five enforcement layers, the rails, the approval capabilities and the OS sandbox — is
    described in [agent-permissions.md](agent-permissions.md).
  - `browser4.agent.allowExternalAccess` *(default: `false`)* — **deprecated**, prefer `access`.
    Whether file tools may resolve paths outside the workspace; projected into every preset.
    Advisory only: it relaxes a string-layer check, so it does not widen what the OS sandbox
    (`browser4.agent.sandbox`) lets a process reach.
  - `browser4.agent.allowTaskWorkspaceWrites` *(default: `true`)* — whether a run may write
    **other tasks' workspaces**
    (`<app data>/agent/<yyyy>/<MM>/<dd>/<agent-uuid>/workspace[.<task-id>]`), so a deliverable can be
    handed to a next task or a previous run finished. Only directories that are a task workspace by
    layout are added: `workspace.archive`, `<app data>/agent/skills` and isolated coding worktrees
    stay out, the access preset still decides whether anything may be written, and the credential
    rails are untouched. The cost of the default is that a run can overwrite or delete another
    task's deliverables, so `filesChanged` proves the files it names were **written by** this run,
    not **produced** by it. `false` restores the workspace-only write boundary (the previous
    behaviour) and with it the attribution guarantee.
  - `browser4.agent.taskWorkspaceWriteDays` *(default: `7`, clamped to `1..400`)* — how many of the
    newest day directories the task-workspace scan looks at (the window above); at most
    `TaskWorkspaces.MAX_ROOTS` (64) workspaces are in scope, newest first.
  - `browser4.agent.allowDestructive` *(default: `true`)* — **deprecated**, prefer `access`.
    When `false`, `delete`/`copy`/`move` are refused. It is **not** a read-only switch: `write`/
    `append`/`replace` stay allowed — use `access=read` (or `read-build`) for that.
  - `browser4.agent.shell.pathGuard` *(default: `on`)* — **deprecated**, advisory only.
    When `off`, the shell stops rejecting command arguments that name credential locations
    (`~/.ssh`, `~/.aws`, `~/.browser4`, …). This check is a fast-fail UX, not a security
    boundary: prompt-injected scripts can spell a path it never sees, so enforcement comes from
    the OS sandbox (`browser4.agent.sandbox`). It does **not** relax the protected subtrees:
    `.browser4` and `.github/workflows` are refused as shell **writes** — a redirection target, a
    path argument of a mutating command (`del`, `cp`, `Set-Content`, `Remove-Item`, …) and a `cd`
    into them — whatever this property says. Reading there is allowed: the ledger of the previous
    task is a read, and `type .browser4/…` / `coding.read` must both work. Only for local
    debugging; leave it on.

  ```bash
  BROWSER4_SERVER_OPTS="-Dbrowser4.agent.access=read-build" browser4-cli open
  ```

* **`browser4.agent.shell.background.*`** *(JVM system properties; defaults: 3600 / 8 / 8388608 / 60 / 64)*
  Bounds for `coding.shell` background sessions (`background=true`, or `browser4-cli code shell
  --background`). A background call returns a session handle immediately instead of blocking, so
  these decide how long such a process may live and how many of them the executor keeps:

  | Property | Default | Meaning |
  |---|---|---|
  | `browser4.agent.shell.background.maxSeconds` | `3600` | Ceiling for `timeoutSeconds` when `background=true` (the synchronous ceiling stays 600 s). Reaching it kills the process tree and the session reports `TIMED_OUT`. |
  | `browser4.agent.shell.background.maxSessions` | `8` | Concurrent RUNNING sessions per shell instance; one more start is refused with an actionable message instead of silently replacing a session. |
  | `browser4.agent.shell.background.logCapBytes` | `8388608` (8 MiB) | Per-stream spool cap under `<workspace>/.b4scratch/.shells/`. Past it writes stop and `shellOutput` reports `dropped=<n>B`; that output is not recoverable. |
  | `browser4.agent.shell.background.retainMinutes` | `60` | How long a finished session stays addressable by `shellOutput`/`shellStatus`. |
  | `browser4.agent.shell.background.maxRetained` | `64` | How many finished sessions are kept; the oldest are evicted with their spool files. |

  Missing, blank, non-numeric or non-positive values keep the default — a typo must not silently
  remove the cap it was meant to set.

* **`browser4.agent.readPaths`** *(JVM system property; default: the Browser4 data root,
  `~/.browser4`, the CLI workspace owning the data root + the source checkout)*
  Folders the coding tools may **read** although they are outside the task workspace. The built-in
  roots already cover Browser4's own folders, which is what makes "read the previous task's log" or
  "inspect the runtime temp files" work at all:

  - the data root — `app.data.dir` when set, else `~/.browser4` (`logs/`, `data/`, `memory/`, the
    per-task `agent/…/workspace.<id>` trees and Browser4's own `tmp/`);
  - `~/.browser4` itself, always: a managed (`--workspace`) backend puts its data root under
    `<home>/workspaces/<checkout>/app-data`, while the task ledger (`async-tasks.json`) and the
    other runs' workspaces stay under the home — without this root a task could not answer "what
    happened to the previous task?";
  - the CLI workspace that owns `<app data>` (accepted only when it holds `async-tasks.json` /
    `cli-state.json`), so a task asked to report its own status can read the ledger;
  - the source checkout the backend was started from, when there is one (a packaged runtime has
    none; a task workspace mirrors the checkout, but the real tree also has `.git` and untracked
    fixtures).

  Add more folders with a separator-separated list (`;` on Windows, the platform path separator
  elsewhere; `~` is expanded, blank entries are ignored):

  ```bash
  BROWSER4_SERVER_OPTS="-Dbrowser4.agent.readPaths=D:/corpus;%TEMP%" browser4-cli open
  ```

  The roots are **read-only**: `write`/`append`/`replace`/`delete`/`copy`/`move` stay confined to
  the workspace, its mirrored module roots, the **checkout those mirrors come from** (a task that
  mirrors a repository may edit the repository it is developing — a boundary grant, not a readable
  root) and, unless `browser4.agent.allowTaskWorkspaceWrites=false`, the other tasks' workspaces in
  the day window above; a write into a readable root is refused (the audit counts it as `READ_ONLY`;
  the model gets `PERMISSION_DENIED | code=PATH_DENIED` with the hint). The shell's *working
  directory* is restricted to those project roots too: the checkout is a valid `workingDir`, a
  toolchain cache (`%TEMP%`, `~/.m2`, the JDK, `C:\Windows`) is not. Use
  `browser4.agent.allowExternalAccess=true` for a deliberate, audited write escape hatch. Reading is
  independent of the preset — `--access read` narrows workspace *power*, not the readable roots —
  and `coding.permissions` prints the roots in effect. The OS credential stores
  (`~/.ssh`, `~/.aws`, `~/.gnupg`, `~/.config/gcloud`) stay refused even when a readable root
  contains them.

* **`browser4.agent.workspace`** *(JVM system property; default: auto-detected)*
  Repository root the coding tools treat as the workspace. When unset, the backend walks up from
  its working directory looking for the `ROOT.md` + `pom.xml` pair; if that fails it uses the
  working directory. The CLI injects the repository root when it starts the backend from a source
  tree, so `coding.*` operates on your checkout rather than the runtime bundle.

  A coding `agent run` now executes in an isolated **git worktree** of the checkout
  (`<repo>/.browser4/worktrees/<task-id>`) and merges the change back as a patch, so the
  main checkout is never edited during the run. `coding.permissions` prints the resolved
  root and the isolation facts (`merge` = `applied` | `refused` | `pending`).

  Related: `browser4.agent.workspace.isolation` (default `worktree`; `off` restores the
  pre-2026-11 in-place/mirror behaviour). The older `coding.devTask` path uses the same
  switch and merges only on success.

  Not the same as the CLI's `agent run --workspace <dir>`: that one names **one task's**
  directory and runs it in place (no worktree, no merge, nothing archived), while this
  property names the checkout every coding task mirrors/worktrees from. A `--coding` task
  may not point `--workspace` at this checkout — it would bypass the worktree and its
  verify-gated merge.

* **`browser4.agent.isolation.requireVerify`** *(default: `true`)*
  A coding run that changed code is merged back only when `coding.verify` produced a
  **passing** verdict covering the changed modules. Documentation-only changes need no
  build, and neither does a change no Maven module owns (`bin/`, `chrome-extension/`): there,
  no `-pl` build could compile it, so any passing verdict will do — in practice
  `coding.verify(checks="repo-consistency")`, which scans the tree without starting a
  process. The verdict still has to describe the tree being merged in both cases
  (content digest, else timestamp). A refused merge fails the task and keeps the
  worktree; nothing is applied.

* **`browser4.agent.lock.staleHours`** *(default: `12`)*
  One coding task per checkout at a time (`.git/b4-coding.lock`). A lock whose process is
  gone, or older than this, is taken over with a warning; a live lock makes the second
  task fail immediately, naming the holder.

* **`browser4.agent.protected.extra`** *(default: empty)*
  Comma-separated, workspace-relative paths merged into the protected set. The launch
  path is protected by default (`b4w.*`, `bin/build.ps1`, `bin/recover.ps1`,
  `build-runtime-bundle.ps1`, `mvnw*`, `.mvn/`): a task must not edit how the backend
  starts or how it is repaired.

* **`browser4.agent.shell.forbidBootstrap`** *(default: `on`)*
  `coding.shell` refuses `b4w build|stop|install|upgrade|uninstall|recover` and the
  bootstrap build/recovery scripts — rebuilding the runtime that executes the task is
  operator work. `coding.mvnBuild` / `coding.verify` are unaffected.

* **`browser4.agent.trace.retentionDays`** *(default: `7`)*
  Every agent run writes its trace under `<data>/logs/agent/<time>/<uuid>/` — the exact
  prompt the model saw, complete tool arguments and outputs, the page timeline. It is the
  full audit trail of a run, which is why it cannot live forever: the periodic compaction
  deletes run dirs whose last activity is older than this, and empties the date dirs they
  lived in. `0` keeps everything (the backend logs a reminder that disk use is then
  unbounded). Credential-bearing tool arguments, results and URL query parameters are
  redacted **when the trace is written**, so a password typed into a form never reaches
  the file in the first place. The per-round prompt dumps (`cli-prompt/…request.json`, the exact
  messages the model saw) are redacted **per message** for the same reason. A task's trace is
  reachable by the id a caller knows: `GET /api/commands/{id}/trace` lists the artifacts and
  `GET /api/commands/{id}/trace/{file}?offset=&limit=` pages one (every line is redacted again
  on the way out, which also covers a trace an older build wrote).

* **`browser4.agent.goal.mode`** *(default: `pinned`)*,
  **`browser4.agent.goal.maxChars`** *(default: `800`)*,
  **`browser4.agent.goal.maxSteps`** *(default: `12`)*,
  **`browser4.agent.goal.reassertEveryRounds`** *(default: `6`)* and
  **`browser4.agent.finish.planCheck`** *(default: `reject`)*
  Every agent task — `agent run "<task>"`, a task submitted over MCP, an `-i` session —
  runs under a **goal**: the instruction it was submitted with. The goal is engine state,
  not part of the conversation, so it is re-rendered into **every** model request (the
  `## Goal (pinned by the engine …)` block at the tail). That is the point: a long run is
  compacted, repaired and nudged, and the original instruction is the first thing
  compaction removes, so a 40-round run used to be able to forget what it was asked to do.
  The block also carries the plan the run committed to (`goal.plan`) and its progress, so
  the target and the work stay in view together.

  The goal is **immutable from inside the run**: no tool the model can call changes it. A
  run that cannot meet it reports that (`problems` in `system.taskComplete`) or marks the
  plan step `dropped` with a reason. Only the operator can move it —
  `POST /api/commands/{id}/goal`, the MCP tool `command.goal(id, text)`, or `/goal <text>`
  in an interactive session — and every change becomes a `goal.changed` step carrying the
  previous goal, the reason and the new revision, plus a user turn that tells the model.
  A one-shot task has nobody typing at it, and no tool reaches this channel from inside the
  run either: its goal moves only when an operator explicitly replaces it over the API
  (`POST /api/commands/{id}/goal`, `command.goal`), and an unknown or finished task is
  refused with `accepted=false` and the reason.

  `browser4.agent.goal.mode=off` restores the pre-goal-mode engine (no pinning, no plan
  gate). `maxChars` bounds the goal text kept verbatim; `maxSteps` bounds the plan (a model
  that writes 500 steps must not push real work out of the context window).
  `reassertEveryRounds` adds an explicit "restate the goal, name your step" line every N
  rounds — a model stops acting on a paragraph it has read 30 times — and `0` disables it.

  `browser4.agent.finish.planCheck` decides what happens when the declared plan still has
  open steps at completion: `reject` (default) sends the pending steps back for up to
  `browser4.agent.repair.maxRounds` rounds — finish them, or drop them with a reason — and
  otherwise fails the task with those steps as evidence; `warn` logs the gap and accepts
  the completion. A step is **open** when it is `pending`, or `dropped` without a reason: a
  bare "dropped" is indistinguishable from forgetting it.

  What the gate cannot do is judge whether the plan *serves* the goal — that is semantic.
  It guarantees the goal stays visible, only an operator can move it, and the work the run
  promised is either done or honestly dropped; the rest is what `/goal`, `agent supervise`
  and the `goal.*` steps are for.

* **`browser4.agent.session.contextEnabled`** *(default: `true`)*,
  **`browser4.agent.session.contextTokens`** *(default: `24000`)*,
  **`browser4.agent.session.memoryTokens`** *(default: `2000`)* and
  **`browser4.agent.session.contextTtlMinutes`** *(default: `720`)*
  Tasks of one agent session are separate runs, so each new task receives the **actual
  conversation of the earlier tasks** as a `## Session context` block: what the user asked
  (and every steering line typed into it), the model's own messages, every tool call with
  its result, and how each task ended (`done` / `failed` / `cancelled`, its files, and the
  workspace they live in). That is what makes `agent run -i` — and any client that submits
  several tasks under one `sessionId` — continue the session instead of restarting from
  zero: the next run sees the same context the previous run saw, not a summary of it. The
  block states only what the transcript **is** — it does not tell the model which
  instruction is the current goal, which one was abandoned, or how to treat the history:
  that judgement is the model's, and a deployment that wants to steer it supplies its own
  text with `browser4.agent.systemPrompt.*` (below).

  **The transcript is compressed by the model when it grows.** The block rides in every
  prompt of the next run, so once the rendered transcript crosses `contextTokens`
  (estimated at 4 characters per token) the runner asks the model — with a dedicated
  *compression instruction* — to fold the older turns into a record of about `memoryTokens`.
  The instruction asks for a **factual record** (instructions as worded, decisions, paths,
  URLs, selectors, ids, formats, error strings, numbers, how each task ended) and for no
  goals, priorities, recommendations or conclusions the transcript does not contain. It
  does not impose an order of importance; what the record means for the next task is the
  model's to decide.

  The **newest task's turns are never folded**, and a second compression receives the first
  memory as input, so nothing is lost across folds. If the compression call fails, the
  transcript is sent uncompressed and the failure is logged: losing the session's memory is
  worse than a long prompt.

  Set `contextTokens` to `0` (or `contextEnabled=false`) to disable the injection; a
  one-shot `agent run` is unaffected either way, because the first task of a session has
  nothing to remember. `agent run -i`'s `/new` starts a fresh context on purpose (a new
  session id ⇒ a new conversation).

  **The session's memory survives a backend restart.** The conversation is written to
  `agent-session-context.jsonl` (beside the task registry, one row per task start/end and
  per steering line, the last row per session id winning), so the CLI keeps submitting to
  the same `sessionId` and the next task re-reads what the session did instead of silently
  starting from zero. Rows older than `contextTtlMinutes` are ignored — a `-s work` typed
  again days later cannot resurrect an unrelated session — and `contextTtlMinutes=0` keeps
  the conversation in memory only. The anonymous `DEFAULT` session (every session-less
  `agent run` / MCP caller) is deliberately never persisted, so unrelated one-shot tasks
  cannot inherit each other across restarts; an `agent run -i` started without `-s` derives
  its own `interactive-<hash>` session id (printed in the banner) instead of joining that
  pool.

  A steering line that arrives after the task's last model round can no longer be delivered:
  it is reported (`⚠ steering not delivered — the task ended first`) and appended to the
  transcript as an undelivered user instruction, so the next task still honors it.

  **While the process lives, the next task continues the real conversation.** The session
  also keeps its actual message list: the runner hands it to the next run, which appends the
  new task as a user message, so the model sees the earlier tasks' assistant messages and
  their tool calls **with the results** instead of a text rendering, and never re-executes a
  tool whose output it already has. That list is measured and folded by the tool loop's
  compressor (round boundaries, window-aware pressure, provider usage — see
  `browser4.agent.context.windowTokens`), so it grows under the same rules as a single
  task's history. It is not persisted: after a backend restart the compacted transcript
  above is the continuation. Set `browser4.agent.session.continuousMessages=false` to keep
  the transcript-only behaviour, and `browser4.agent.toolLoop.carryRoundMessages=false` to
  keep each outer round on the bounded digest instead of the real round messages.

  ```bash
  BROWSER4_SERVER_OPTS="-Dbrowser4.agent.session.contextTokens=48000 -Dbrowser4.agent.session.memoryTokens=3000" browser4-cli open
  ```

* **`browser4.agent.systemPrompt.override`** / **`browser4.agent.systemPrompt.overrideFile`**,
  **`browser4.agent.systemPrompt.extra`** / **`browser4.agent.systemPrompt.file`** *(default: unset)*
  Operator-supplied system-prompt text. The built-in prompt states the engine's own contract
  (role, tools, permissions, completion) and carries no statement about what a session's
  history means; this is where a deployment adds its own framing or guidance instead of
  patching the backend.

  - `override` / `overrideFile` replace the **role preamble** (the "who you are / how to
    work" text). The resident CLI reference, the context-hygiene section, the permissions
    block and the `system.taskComplete` contract are still appended: a replacement cannot
    strip the rules a run needs to finish or its boundary description.
  - `extra` / `file` are appended after the built-in prompt — last, so they have the final
    word. The two can be combined with an override.
  - `.file` variants read a UTF-8 text file; a missing/unreadable file is logged and
    ignored, and the built-in text is used. Any value is truncated to 64 000 characters.
  - Keys are read from the session config, so they can be set globally
    (`application-private.properties`, `BROWSER4_SERVER_OPTS`) or per session.

  ```properties
  browser4.agent.systemPrompt.file=/etc/browser4/prompt-extra.md
  # or replace the role framing entirely:
  browser4.agent.systemPrompt.overrideFile=/etc/browser4/role.md
  ```

* **`browser4.agent.context.windowTokens`** *(default: `0` = unknown)* and
  **`browser4.agent.context.reserveTokens`** *(default: `16384`)*
  The in-task tool-loop compaction pressure point. When the model's context window is configured,
  the threshold becomes `windowTokens - reserveTokens` (pi's `shouldCompact`), so a 200k model
  compacts near 184k instead of at a flat value and a small model does not overflow first; the
  reserve covers what the conversation is not (the next response's output and the tool
  specifications re-sent with every request). `windowTokens=0` keeps the legacy flat
  `browser4.agent.toolLoop.compressionThresholdTokens` (default `60000`). The retained tail is
  capped at half the threshold, so a small window still leaves a foldable region. The pressure
  decision prefers the **provider-reported** context size of the last request (prompt + completion,
  cache reads included) over the char estimate (`length/3.5`, which under-counts CJK and tool JSON),
  and falls back to the estimate after every compaction; the estimate still covers the messages
  appended after the measured request. A second fold of the same conversation uses the incremental
  merge instruction (`<compacted-summary>` present) so older facts survive instead of being
  re-summarized away. Budget aborts during summarization are rethrown, never disguised as
  compaction failures.

  ```bash
  BROWSER4_SERVER_OPTS="-Dbrowser4.agent.context.windowTokens=200000 -Dbrowser4.agent.context.reserveTokens=16384" browser4-cli open
  ```

* **`browser4.agent.session.continuousMessages`** *(default: `true`)* and
  **`browser4.agent.toolLoop.carryRoundMessages`** *(default: `true`)*
  Continuous conversation (pi's model): the session's real message list is handed to the
  next task, and each outer round continues from the assistant tool-call messages plus
  their tool results instead of a bounded digest. Both keep the tool-call/tool-result pairs
  intact, which is what lets `ToolLoopCompressor` fold that history at round boundaries and
  what stops the model from re-running a tool it already ran. `continuousMessages=false`
  returns to the transcript-only continuation; `carryRoundMessages=false` returns each outer
  round to the digest + nudge form (the pre-2026-11-21 behaviour). Neither changes the
  per-task token budget or the model's output cap.

* **`browser4.agent.intent.enabled`** *(default: `true`)*
  Ask the model to state the purpose of each next step, and report that line as a
  `model.intent` step in the task's event log. The line accompanies the tool call the model
  is about to make (`Intent: <what> — <why>`, at most 25 words), so `agent run --follow`,
  `agent run -i` and the web console can show *why* a tool is running instead of only which
  one — the text next to a tool-calling response used to be dropped.

  One switch covers both halves: `false` removes the prompt section too, so nothing is paid
  for a line nobody renders. It can be overridden per task — `command.run(intent=false)`,
  `POST /api/commands/plain?intent=false` (what the web console's «下一步意图» switch sends),
  `agent run -i`'s `/intent off` — and the override is reset when the task ends, like the
  other per-task flags.

* **`browser4.agent.title.enabled`** *(default: `true`)*
  Give each agent task a short, model-written title. Shortly after a task starts the runner sends
  one small request of its own («name this task in at most 16 CJK characters / 8 words, same
  language as the task») and publishes the answer as a `task.titled` step and as `title` on the
  status envelope (`GET /api/commands/{id}/status`) and on the session's task rows
  (`GET /api/agent/sessions`). The web console (`agent run -i`) shows it as the task panel's
  heading and in the session list, in place of the often long instruction.

  It never blocks or fails the task: the request runs beside it, gives up after 20 seconds, and
  is logged at debug when the model is unavailable or answers nothing usable — the run then
  simply stays unnamed and the views fall back to the instruction. Set `false` to skip the
  request altogether.

  ```bash
  BROWSER4_SERVER_OPTS="-Dbrowser4.agent.title.enabled=false" browser4-cli open
  ```

* **`browser4.agent.askUser.enabled`** *(default: `true`)*
  Let a running task ask the operator a question with
  `system.askUser(question, options?, allowFreeText?, timeoutSeconds?)` and **block** until it is
  answered. The CLI (`agent answer`, `/answer` in `-i`), the web console's question card and MCP
  clients (`command.answer`) all deliver the answer. The status word stays `running`; the question
  is exposed as `pendingQuestion` (`questionId`, `question`, `options`, `allowFreeText`, `expiresAt`)
  on `GET /api/commands/{id}/status`, so `agent status` / `agent supervise` can say the run is
  waiting for a human instead of looking slow. An unanswered question is **not** a task failure:
  the tool returns `not answered: timeout` / `not answered: task cancelled` as an ordinary tool
  result. Only one question may be pending per task; a second one is rejected. Set `false` to keep
  the tool defined but answer `rejected: askUser is disabled`.

* **`browser4.agent.askUser.defaultTimeoutSeconds`** *(default: `300`)*
  How long an unanswered question waits before the tool returns `not answered: timeout`.

* **`browser4.agent.channelSelection.enabled`** *(default: `true`)*
  Make every browsing agent task choose the browser channel it drives before it drives anything.
  Before the first model round the backend runs `browser4-cli discover` and puts the listing into
  the system prompt; the model then picks the channel with `b4.selectChannel(command, reason)`
  (`reuse`, `attach …` or `open …`). Until that call succeeds, `b4.run` and `b4.batch` answer
  `PERMISSION_DENIED | code=CHANNEL_NOT_SELECTED` for everything except read-only probes
  (`discover`, `attach --list`, `list`, `status`, `version`, `help`, any `--help` / `-h`) and
  `close`; `attach` and
  `open` are reachable only through `b4.selectChannel`, for the first choice and for every later
  switch, each with its reason. `--coding` tasks are exempt. Each browsing task ensures a
  `discover` listing — its own 30 s deadline (killed at 45 s, partial output kept), whose
  managed-sessions probe is bounded to 3 s (`BROWSER4_CLI_DISCOVER_SESSIONS_TIMEOUT_SECS`,
  1–30) so a slow backend cannot consume that deadline, and
  the CLI never starts or restarts a backend for it; a successful listing is cached for 30 s in
  the session (invalidated by `attach`/`open`/`close`) so consecutive tasks reuse it, and the
  preflight asks for `--no-recommend` because the prompt already carries the decision order;
  listing cut to 6,000 characters for the prompt; a failed or timed-out listing becomes an
  `environment unavailable: …` line and never fails the task. Set `false` to restore the old
  behaviour, where the first `goto` launched a fresh headless Chrome on the unnamed session slot.

  ```bash
  BROWSER4_SERVER_OPTS="-Dbrowser4.agent.channelSelection.enabled=false" browser4-cli open
  ```

* **`browser4.agent.copyTaskInputs`** *(default: `true`)*
  Before a task runs, copy the files its instruction references but that live outside the agent
  workspace into `<workspace>/.b4inputs/`, and tell the model the workspace-relative paths in the
  user message. Without this, a browsing task that names a repository or absolute path can only hit
  `PERMISSION_DENIED | code=PATH_DENIED` — a real run spent ten minutes hunting such a fixture.

  Limits: regular files only; at most 20 files, 10 MB each, 25 MB total; credential locations
  (`~/.ssh`, `~/.aws`, `~/.gnupg`, `~/.config/gcloud`, `~/.browser4`) are never copied; a path already
  readable from the workspace (including the coding mirror) is left alone; references that do not
  resolve are ignored. The import runs under every access preset (`read` included): `.b4inputs/`
  is the task's input sandbox, not the user's files. Set `false` to keep the instruction exactly
  as the user wrote it.

  ```bash
  BROWSER4_SERVER_OPTS="-Dbrowser4.agent.copyTaskInputs=false" browser4-cli open
  ```

* **`browser4.agent.shell.workspaceBoundary`** *(default: `on`)*
  When `browser4.agent.allowExternalAccess` is off, `coding.shell` refuses arguments that
  are literal absolute paths (or `..` escapes) outside the workspace — the file tools
  already refused them. Toolchain locations (`java.home`, `~/.m2`, `~/.gradle`, the temp
  dir, `%SystemRoot%`), build launchers (`mvnw`, `python3`, `*.exe`/`*.cmd`/`*.ps1`) and
  credential locations keep their previous behaviour. `b4.run`'s `file://` URLs and
  `upload` paths are refused under the same condition. Like `pathGuard`, this is an
  advisory fast-fail check, not a security boundary; the OS sandbox (`browser4.agent.sandbox`)
  is what a process cannot cross. Set `off` only for a local workflow that genuinely needs
  to pass an absolute external path.

### Auto-generated skill summaries (agent skill auto-summary)

After a successful agent task, the backend can distill the run into a reusable
`SKILL.md` draft under `<app data>/agent/skills-drafts/`. The whole mechanism is
**off by default** and is a best-effort post-success side effect: any failure is
logged and swallowed, never changing the task's success status or verdict. Drafts
are reviewed and promoted manually through `GET /api/skills/drafts` and
`POST /api/skills/drafts/{id}/promote`, or auto-registered only when
`registerMode=auto`. Repeated similar runs append a new `## Examples` entry to the
existing skill and bump its patch version instead of creating duplicates.

All are JVM system properties (set with `BROWSER4_SERVER_OPTS` or `-D…` when you
start the backend). They are **not** read from `application.properties` — the
entries there are documentation comments only.

Except for `draftsDir`, every key above is also a runtime override: change it at
`/config.html` (linked from the agent console settings, grouped under **Skills**)
or through `PUT /api/config/{key}`. The override lives in backend memory, takes
effect on the next task, and is cleared on restart. `draftsDir` is resolved when
the backend starts and stays a JVM property only.

The config page also renders a read-only block fed by `GET /api/system/config`,
grouped into **Service / Browser / Agent / Storage / Runtime**:

- **Service** — listening port, servlet context path, the async request timeout,
  and whether the opt-in MCP-over-HTTP endpoint is enabled.
- **Browser** — server-wide display/profile defaults, the stealth injection switch,
  every channel the resolver registry would accept (built-in and ServiceLoader
  resolvers included), and the *effective* stealth / humanization provider id.
- **Agent** — the sandbox backend, workspace isolation mode, and the default access
  preset. These are JVM system properties, so the page shows the values the running
  process actually uses.
- **Storage** — the resolved data directory. `GET /api/doctor/data-paths` lists the
  per-subsystem locations and which property won the priority chain.
- **Runtime** — Java version, OS, JVM max heap, CPU count, and the default file encoding.

Those values describe the running process, so they are displayed for diagnostics
and cannot be overridden from the page.

* **`browser4.agent.skill.summary.enabled`** *(default: `false`)* — master switch.
  `false` (the default) makes every downstream step a no-op, so there is zero
  behaviour change unless explicitly enabled.
* **`browser4.agent.skill.summary.registerMode`** *(default: `draft`)* — one of
  `draft` (write the draft only, never register — the most conservative usable
  value), `auto` (register a validated draft into the runtime registry), or `off`
  (disable even when `enabled=true`). `auto` never replaces a skill it did not
  deploy itself, or one whose deployed `SKILL.md` was edited afterwards: a taken
  name gets a `-2`, `-3`, … suffix, and an append that would overwrite such a
  skill is refused and kept in the draft.
* **`browser4.agent.skill.summary.minRounds`** *(default: `1`)* — minimum agent
  rounds a task must reach before a summary is considered. Browse and research
  tasks complete in a single round regardless of how many tools they call, so the
  work bar is carried by `minToolCalls`; raise this only if you want multi-round
  (plan → act → verify) runs exclusively.
* **`browser4.agent.skill.summary.minToolCalls`** *(default: `5`)* — minimum tool
  calls a task must make before a summary is considered.
* **`browser4.agent.skill.summary.browseScoreGate`** *(default: `true`)* — whether
  a run **without** file mutations (browse/research) must pass the reuse score
  below. On by default; runs that did change files skip this bar. Set it to `false`
  to let every no-mutation successful run generate a draft (debug only — the only
  quality bar for those runs then disappears).
* **`browser4.agent.skill.summary.browseMinScore`** *(default: `6`)* — reuse-score
  bar for runs without file mutations (browse/research). The score is
  `toolKinds + 3 × strategySwitches − 2 × verbatimRetries`, where a strategy switch
  is a failed call followed **later** by a successful different approach for the
  same tool, and a verbatim retry is the same tool called again with identical
  arguments. Read-back tools (snapshot/summary/scrape/extract/read/verify/diff/
  taskComplete) are excluded from the pairing, so the "act then read back" pattern
  does not count as a correction. A single-pass simple run scores low and is
  skipped; a multi-round run that corrected itself scores high.
* **`browser4.agent.skill.summary.dedupSimilarity`** *(default: `0.85`)* — Jaccard
  similarity threshold (`0.0`–`1.0`) over prompt tokens; a hit at or above this
  routes the run to the existing skill's append path instead of creating a new draft.
* **`browser4.agent.skill.summary.cooldownHours`** *(default: `6`)* — hours before
  the same fingerprint can be appended to again; within the window the run is skipped.
* **`browser4.agent.skill.summary.draftsDir`** *(default: `<app data>/agent/skills-drafts`)*
  — override the directory where generated drafts and the dedup `index.json` are stored.

```bash
BROWSER4_SERVER_OPTS="-Dbrowser4.agent.skill.summary.enabled=true -Dbrowser4.agent.skill.summary.registerMode=auto" browser4-cli open
```

### Agent permission switches at a glance

All are JVM system properties (set with `BROWSER4_SERVER_OPTS` or `-D…` when you start the backend).

| Switch | Default | Effect / failure semantics |
|---|---|---|
| `browser4.agent.sandbox` | Windows: `windows-acl` (fresh install, and a one-time upgrade of an existing one); `windows-low-il` is the recommended opt-in for coding-only work; `off` elsewhere until P2 | OS enforcement for `coding.shell`/`coding.runCode`, and for the file mutations on `windows-low-il`/`windows-appcontainer`. Unavailable backend, unknown id or unimplemented id → task fails (`SandboxUnavailableException`); never falls back. A denial becomes `code=SANDBOX_DENIED`. A persisted `v2:off`, or `-Dbrowser4.agent.sandbox=off`, keeps the historical unsandboxed behaviour. `windows-low-il` confines writes and credential reads but **not** the network. |
| `browser4.agent.sandbox.account` | `browser4-agent` | Windows sandbox account. Missing account/credential or failed ACLs → hard failure at task start. |
| `browser4.agent.workspace.isolation` | `worktree` | Coding tasks run in an isolated git worktree and merge back as a patch; `off` restores in-place execution. A coding task whose workspace is **not** a git work tree fails with instructions (installing git, or setting this to `off`) instead of degrading to the mirror, whose writes reach the checkout with no merge step. A patch larger than 32 MiB is refused too: keep build output and binary assets out of the change set. |
| `browser4.agent.isolation.requireVerify` | `true` | A code change is merged only with passing `coding.verify` verdicts covering **every** changed module (one verdict covers several via `-am`; a Rust + Kotlin change needs one per ecosystem) **that still describe the tree being merged**: `coding.verify` records `verifiedAt` + a content digest, and a file written after the verdict refuses the merge with "re-run verify for the final change set". Documentation paths and paths no module owns (`bin/`, `chrome-extension/`) add no requirement of their own; a change set with **no** owned module needs one passing verdict of any kind (e.g. `checks="repo-consistency"`), still bound to the final tree by the same digest/timestamp check. |
| `browser4.agent.lock.staleHours` | `12` | One coding task per checkout — `agent run --coding` **and** `coding.devTask(execute=true)` both take `<repo>/.git/b4-coding.lock`, because both can merge into that checkout. A lock older than this is taken over, as is one whose pid is gone **on this host**. A lock written by another host (a checkout reached over a share) is judged by age only — a same-numbered pid here says nothing about the other machine's holder. |
| `browser4.agent.protected.extra` | empty | Extra workspace-relative paths a task may not modify (defaults already cover `b4w.*`, `bin/build.ps1`, `bin/recover.ps1`, `build-runtime-bundle.ps1`, `mvnw*`, `.mvn/`). |
| `browser4.agent.isolation.keep` | `3` | Isolated worktrees always retained (newest by task activity — the ledger's end/start time, falling back to the directory mtime — first). Older ones are reclaimed with `git worktree remove` once they also exceed `isolation.maxAgeDays` **and** their manifest proves the task merged — a tree whose change never reached the checkout (refused, failed, cancelled, crashed, still running) is never reclaimed, and neither is one with no manifest. |
| `browser4.agent.isolation.maxAgeDays` | `7` | Worktrees younger than this are never reclaimed, whatever `keep` says. |
| `browser4.agent.isolation.gc` | `on` | Reclaim stale worktrees at the start of a coding task, while the checkout lock is held. `off` disables. Patches and `refs/b4/*` stay as revert handles. A refused/failed run has **no** patch until a merge is attempted, so its worktree is the only copy of that work — reclaim it deliberately (`b4w recover --prune --force`), never by age. |
| `browser4.agent.isolation.gc.dryRun` | `false` | Log what the worktree sweep would remove without removing it. |
| `browser4.agent.isolation.reuse` | `task` | `session` makes the tasks of one agent session share `<repo>/.browser4/worktrees/session-<id>`, reset to the current baseline between tasks. Reuse is taken only when the previous task **merged**; a refused/interrupted task keeps its tree and the next task gets a fresh one. |
| `browser4.agent.isolation.shadowBoot` | `off` | Boot probe before merge: compile the worktree, start it on a spare port and require `/health`. `auto` = boot-chain modules only, `always` = any code change. Costs a Maven compile plus a JVM start per probe; `off` until measured on your machine. |
| `browser4.agent.isolation.shadowBootTimeoutSeconds` | `120` | How long the probe waits for `/health`. |
| `browser4.agent.isolation.shadowBootBuildTimeoutSeconds` | `600` | Compile budget for the probe (the worktree's changed modules with `-am`). |
| `browser4.agent.access` | `full` | Access preset (`full` / `write` / `read-build` / `read`). Unknown backend value is logged and falls back to `full`; an unknown `--access` flag is rejected. |
| `browser4.agent.readPaths` | data root + source checkout | Folders the coding tools may read outside the workspace, read-only (`;`-separated, `~` expanded). Credential stores (`~/.ssh`, `~/.aws`, `~/.gnupg`, `~/.config/gcloud`) stay refused whatever the list says. |
| `browser4.agent.access.unattended` | unset (`full` + network) | Preset derived for a task with no TTY. `deny` removes workspace power entirely; explicit `--access` wins; the derivation is audited `ACCESS_APPROVED(source=default)`. Unknown value warns once and stays `full`. |
| `browser4.agent.allowTaskWorkspaceWrites` | `true` | A run may also write other tasks' workspaces (`<app data>/agent/<yyyy>/<MM>/<dd>/<agent-uuid>/workspace[.<task-id>]`), inside the `taskWorkspaceWriteDays` window and at most 64 roots; `workspace.archive`, `<app data>/agent/skills` and isolated worktrees stay out, the preset still bounds it. The default costs attribution — `filesChanged` then means "written by this run", not "produced by it"; `false` restores the workspace-only boundary and that guarantee. |
| `browser4.agent.taskWorkspaceWriteDays` | `7` | Day directories the task-workspace scan looks at, clamped to `1..400` (the root cap stays `TaskWorkspaces.MAX_ROOTS` = 64). |
| `browser4.agent.goal.mode` | `pinned` | Pin the task's goal into every model request and gate the plan at finish. `off` restores the pre-goal-mode engine (no pinning, no plan gate). |
| `browser4.agent.goal.maxChars` | `800` | Goal text kept verbatim in the pinned block; longer instructions are truncated with a marker. |
| `browser4.agent.goal.maxSteps` | `12` | Plan steps kept (`goal.plan`); bounds what the pinned block can spend on the plan. |
| `browser4.agent.goal.reassertEveryRounds` | `6` | Rounds between two "restate the goal, name your step" reminders; `0` disables them. |
| `browser4.agent.finish.planCheck` | `reject` | What to do when the declared plan still has open steps at completion: `reject` (repair rounds, then fail with the pending steps as evidence) or `warn` (log only). A step dropped without a reason counts as open. |
| `browser4.agent.shell.workspaceBoundary` | `on` | Advisory fast-fail: refuses literal absolute paths outside the workspace. Not an enforcement layer; the sandbox is. |
| `browser4.agent.shell.forbidBootstrap` | `on` | Refuses `b4w build\|stop\|install\|upgrade\|uninstall\|recover` and the bootstrap build/recovery scripts: a task must not rebuild the runtime executing it. Builds via `coding.mvnBuild`/`coding.verify` stay allowed. |
| `browser4.agent.shell.pathGuard` | `on` | **Deprecated**, advisory: refuses command arguments naming credential locations. Does not relax protected subtrees; sandbox still enforces. |
| `browser4.agent.allowExternalAccess` | `false` | **Deprecated**, advisory: relaxes the string-layer path checks only; does not widen what the sandbox lets a process reach. |
| `browser4.agent.allowDestructive` | `true` | **Deprecated**: `false` refuses delete/copy/move but still allows write/append/replace — use `access=read` for a true read-only task. |

### 📦 `browser.profile.mode` Comparison Table

| Mode           | Description                                                                 | User Data Directory Behavior                             | Use Case            |
|----------------|-----------------------------------------------------------------------------|-----------------------------------------------------------|---------------------|
| `DEFAULT`      | Uses the Browser4-managed default profile.                                 | Shared across Pulsar sessions (not your system browser).  | General purpose     |
| `SYSTEM_DEFAULT` ⚠️ | **[Deprecated]** Uses the system browser's default profile.               | Shares your daily-used browser profile.                   | **Not supported by Chrome ≥ 143** — use attach + state-save/state-load |
| `PROTOTYPE` ⚠️ | **[Advanced]** Uses a predefined prototype profile.                         | Acts as the base for `SEQUENTIAL` and `TEMPORARY`.        | Controlled state inheritance |
| `SEQUENTIAL` ⚠️ | **[Advanced]** Picks a profile from a pool sequentially.                   | Rotates through a pool of pre-initialized directories.     | Avoid session reuse in batch runs |
| `TEMPORARY` ⚠️  | **[Advanced]** Creates a new, isolated profile for each browser instance. | Discarded after session ends.                             | Maximum isolation / stateless crawling |

Set it as the property `browser.profile.mode` (properties file), as the environment variable
`BROWSER_PROFILE_MODE`, or per session (`open --profile-mode <mode>`,
`swarm create --profile-mode SEQUENTIAL|TEMPORARY`). The per-session capability wins over the
server default.

---

### Reusing state from the system browser

To copy your system Chrome/Edge state (cookies + localStorage, or a full
profile) into a Browser4-managed browser, see
[browser-state-import.md](../skills/browser4-cli/references/browser-state-import.md).
The supported flow is: `attach --extension` (or `attach --cdp`) →
`state-save <file>` → `open --fresh` → `state-load <file>`. The
`SYSTEM_DEFAULT` profile mode is deprecated and does not work with Chrome ≥ 143.

---

## 🤖 CAPTCHA Solving (Optional Plugin)

The CAPTCHA solving feature is an **optional plugin** — it only activates when
`browser4-captcha.jar` is on the classpath. Without the JAR, the application
starts normally with no captcha functionality.

### Enabling CAPTCHA

1. **Runtime bundle**: drop the plugin JAR into the `plugins/` directory (or
   `lib/`) — picked up automatically via the `lib/*:plugins/*` classpath
   wildcard. Adding or removing a JAR needs a backend restart. `plugins/` is the
   directory `browser4-cli plugin install` writes to, and it lives inside the
   bundle's build-output tree: a rebuild snapshots the JARs found there and
   carries them over, so an installed plugin survives it (the build reports
   every carried-over JAR and every same-plugin duplicate it dropped).
2. **Development** (`spring-boot:run`): add as a Maven dependency.
3. **Fat JAR**: add `browser4-captcha` as a dependency before building.

From the source tree you can also install via the CLI — pass exactly one JAR
(the CLI rejects a shell-expanded `*.jar` glob):

```bash
# bash
browser4-cli plugin install "browser4-plugins/browser4-captcha/target/browser4-captcha-$(cat VERSION).jar"
# PowerShell
# ./b4w.ps1 plugin install "browser4-plugins/browser4-captcha/target/browser4-captcha-$(Get-Content VERSION).jar"

browser4-cli stop    # the next browser4-cli command auto-restarts the dev backend
```

A development runtime bundle already ships `browser4-{swarm,images,markdown,media,seo}`;
`browser4-captcha` is installed on demand because it needs an external solving
service. The bundle build lists every not-bundled plugin with the exact install
command, and records them in `runtime-bundle.json` (`availablePlugins`).

### Calling the CAPTCHA tools

The plugin registers MCP tools named `captcha_detect`, `captcha_solve`,
`captcha_solve_image`, and `captcha_get_balance` (domain.method `captcha.detect`
maps to snake_case `captcha_detect`). Invoke them from the CLI with the generic
passthrough:

```bash
browser4-cli tool call captcha_detect
browser4-cli tool call captcha_get_balance
browser4-cli tool call captcha_solve --json '{"type": "RECAPTCHA_V2", "siteKey": "<site-key>"}'
```

With no API key configured, `captcha_get_balance` returns
`{"configured": false, "balance": null, "providers": [], "message": "…"}` and
`captcha_solve` fails with "No CAPTCHA solving provider configured".

Result keys per tool (stable, empty values are sent as an explicit `null` / `[]`
instead of being dropped):

| Tool | Keys |
|---|---|
| `captcha_detect` | `isPresent`, `captchaType`, `siteKey`, `action`, `selector`, `confidence`, `metadata`, `waitMillis`, `attempts`, `waited`, `elapsedMillis` |
| `captcha_get_balance` | `configured`, `balance`, `providers`, `message` (only when no provider is configured) |
| `captcha_solve`, `captcha_solve_image` | `token`, `status`, `provider`, `solveTimeMs`, plus `taskId` / `error` when the provider reports them |

### Configuration Properties

| Property | Default | Description |
|---|---|---|
| `captcha.auto.solve.enabled` | `true` | Master switch; set to `false` to disable even when JAR is present |
| `captcha.service.provider` | `CAPSOLVER` | Primary solving service: `CAPSOLVER`, `TWO_CAPTCHA`, `ANTI_CAPTCHA` |
| `captcha.capsolver.api.key` | (none) | API key for CapSolver |
| `captcha.twocaptcha.api.key` | (none) | API key for 2Captcha |
| `captcha.anticaptcha.api.key` | (none) | API key for Anti-Captcha |
| `captcha.solve.timeout.seconds` | `120` | Max wait for a solution |
| `captcha.poll.interval.ms` | `1000` | Interval between solver **status** polls |
| `captcha.detect.poll.interval.ms` | `250` | Interval between detection passes while a `captcha.detect(waitMillis=…)` call waits for a widget to render |
| `captcha.solve.proxy` | (none) | Proxy for solver-service requests; blank falls back to the JVM / environment proxy settings |
| `captcha.detection.enabled` | `true` | Auto-detect CAPTCHAs on page load |
| `captcha.auto.solve.types` | `RECAPTCHA_V2,HCAPTCHA,TURNSTILE` | CAPTCHA types to auto-solve (comma-separated, or `ALL`) |
| `captcha.report.failed.enabled` | `true` | Report failed solves for refund (2Captcha / Anti-Captcha only) |
| `captcha.solve.max.retries` | `3` | Max retry attempts per solve |

### Example

```properties
captcha.auto.solve.enabled=true
captcha.service.provider=CAPSOLVER
captcha.capsolver.api.key=CAP-XXXXXXXXXXXX
captcha.solve.timeout.seconds=180
captcha.auto.solve.types=RECAPTCHA_V2,RECAPTCHA_V3,HCAPTCHA,TURNSTILE
```

### Behavior Matrix

| JAR on classpath | `auto.solve.enabled` | Result |
|---|---|---|
| Yes | `true` (or absent) | CAPTCHA fully active |
| Yes | `false` | CAPTCHA disabled (property blocks it) |
| No | any value | CAPTCHA silently skipped (no error) |

---

## 🧩 Other First-Party Plugins

Property tables for the plugins a development runtime bundle ships
(`browser4-images`, `browser4-media`, `browser4-pptx`). They live in
`plugins/` and are toggled by their own `*.enabled` key.

Where a plugin writes its output matters in development mode: the backend's
working directory is the runtime bundle's build-output tree, so a *relative*
default lands somewhere a rebuild can wipe and a user cannot find.
`browser4-images` and `browser4-media` anchor their defaults at the user's
Browser4 state directory (`~/.browser4/downloads/…`); `browser4-pptx` and
`browser4-markdown` still default to the relative `downloads/pptx` /
`downloads/markdown`, so pass an absolute `outputDir` (or set the property to
one) when the location matters.

### 📷 `browser4-images`

| Property | Default | Description |
|---|---|---|
| `image.enabled` | `true` | Disable the plugin without removing its JAR |
| `image.download.dir` | `~/.browser4/downloads/images` | Destination for `image.download` / `downloadAll` / `downloadBatch`; a relative value resolves against the backend working directory |
| `image.download.timeout.seconds` | `25` | Per-download HTTP budget. Deliberately below the CLI's 30 s default tool-call timeout so the plugin's own actionable error survives; the connect phase is derived from it (`min(value, 10)` s) |
| `image.download.proxy` | (none) | Explicit proxy, e.g. `127.0.0.1:10808` or `http://127.0.0.1:10808`. Resolution order when unset: `image.download.proxy` → `-Dhttps.proxyHost`/`-Dhttp.proxyHost` → `HTTPS_PROXY`/`HTTP_PROXY` → the operating-system proxy (WinINET on Windows) |
| `image.download.max-size` | `52428800` (50 MB) | Largest single download accepted |
| `image.download.concurrent` | `5` | Parallel downloads in bulk mode |
| `image.auto-detect.enabled` | `false` | Detect images on every page load |
| `image.auto-download.enabled` | `false` | Download detected images automatically |
| `image.detect.min-width` / `image.detect.min-height` | `0` | Default size filter for detection |
| `image.detect.skip-svg` | `false` | Skip SVG sources (XML, not raster) |
| `image.detect.skip-data-uris` | `true` | Skip `data:` URI sources |

The detect/download tools take a `dimensionBasis` argument (`rendered`
default, `natural` to filter on intrinsic size) so a minimum-size filter does
not silently mix layout and intrinsic dimensions.

### 🎬 `browser4-media`

| Property | Default | Description |
|---|---|---|
| `media.enabled` | `true` | Disable the plugin without removing its JAR |
| `media.download.dir` | `~/.browser4/downloads/media` | Destination for `media.download` / `media.process` outputs |
| `media.download.timeout.seconds` | `300` | Per-download HTTP budget (media files are large; raise the CLI `--timeout` too) |
| `media.download.max-size` | `524288000` (500 MB) | Largest single download accepted |
| `media.download.concurrent` | `3` | Parallel downloads |
| `media.ffmpeg.path` / `media.ffprobe.path` | `ffmpeg` / `ffprobe` | Binaries used by `media.getInfo`, `process`, `extractAudio`, `trim`, `compress` |
| `media.ffmpeg.timeout.seconds` | `600` | Deadline for one FFmpeg run |
| `media.auto-detect.enabled` | `false` | Detect videos on every page load |

### 📊 `browser4-pptx`

| Property | Default | Description |
|---|---|---|
| `pptx.enabled` | `true` | Disable the plugin without removing its JAR |
| `pptx.output.dir` | `downloads/pptx` | Destination directory for generated decks |
| `pptx.download.timeout.seconds` | `30` | Per-image HTTP budget |
| `pptx.download.total-timeout.seconds` | `60` | Overall deadline for the whole image-download phase; when it expires the deck is written from the images already fetched |
| `pptx.download.max-size` | `10485760` (10 MB) | Largest image accepted per download |
| `pptx.download.concurrent` | `3` | Parallel image downloads |
| `pptx.download.proxy` | (none) | Explicit proxy for image downloads; order: `pptx.download.proxy` → `HTTPS_PROXY`/`HTTP_PROXY` → JVM proxy properties → OS proxy (WinINET on Windows, then the JVM `ProxySelector`). SOCKS entries are ignored (OkHttp cannot express them) |
| `pptx.download.use-system-proxy` | `true` | Set to `false` to skip the OS-proxy lookup |
| `pptx.detect.exclude-selectors` | (none) | Extra CSS selectors whose subtrees are excluded from slide content (site chrome, ad slots) |
| `pptx.detect.skip-svg` / `pptx.detect.skip-data-uris` | `true` / `true` | Sources that cannot be embedded into a slide |
| `pptx.slide.width` / `pptx.slide.height` | `720` / `540` | Slide geometry in points |
| `pptx.slide.max-images` | `2` | Images embedded per content slide |
| `pptx.slide.max-content-blocks` | `6` | Blocks per content slide before a continuation slide is started |
| `pptx.title.max-length` | `120` | Deck/slide title truncation |
| `pptx.auto-generate.enabled` | `false` | Generate a deck on every page load |

`pptx_generate` has no CLI-side deadline of its own: pass `--timeout` large
enough for the download phase (for example `--timeout 300`), or lower
`pptx.download.total-timeout.seconds` to bound the backend instead.

---

## 🔐 Login Verification (`auth check`)

`auth check` is read-only: L0 scans the open page, L1 reads cookie metadata, and L2 performs
one opt-in same-origin `GET` only when `--probe-url` is given. These properties tune the L2
probe; none of them turns L2 on by itself.

| Property | Default | Meaning |
|---|---|---|
| `browser.login.probe.enabled` | `true` | Server-side kill switch for active probes. `false` returns `unknown` with a `probe-disabled` note. |
| `browser.login.probe.timeoutMs` | `3000` | Page-side `fetch` timeout (clamped to 250–30000 ms). |
| `browser.login.probe.minIntervalSeconds` | `30` | Per-host cool-down shared by requests; `0` disables it. A limited probe returns `unknown` with `probe-rate-limited`, never `absent`. |

The result cache is separate: a fresh measurement is reused for its TTL, and `--refresh`
bypasses it. A rate-limited result has TTL 0, so it is not cached as if it were a measurement.

## 🔎 Troubleshooting

### "I configured `OPENAI_*` (or DeepInfra / vLLM / DashScope) but requests still go to DeepSeek"

The routing follows the detection order, not the key you added last. Work through this list:

1. **Look at what won:** `browser4-cli doctor` now prints `Selected key`, `Active model` and a
   warning when several providers compete. `Selected key: DEEPSEEK_API_KEY` while
   `OPENAI_API_KEY` is also listed means a DeepSeek key is still configured somewhere.
2. **Find the other key.** The backend reads, in this order:
   `-D` system properties, environment variables of the **backend process**, and every
   `application.properties` / `application-private.properties` in the working directory,
   `./config/`, the project root, and `~/.browser4/config/conf-enabled/`.
   The shipped `application-private.properties` lists *all* providers — an uncommented
   `deepseek.*` block left over from an earlier setup wins over `openai.*`.
3. **Remove it** (comment the unused block out) and restart the backend: the configuration
   is read once at startup, so editing the file alone changes nothing.
4. **Or force the choice** without editing keys:
   ```properties
   # Every version: skip the provider you do not want
   llm.provider.deny.list=deepseek
   # browser4-base 4.11.20+: select explicitly
   llm.provider=openai
   ```
5. **Check for an empty key.** A line like `deepseek.api.key=` counts as *present* on
   `browser4-base` < 4.11.20 and can hijack the selection; `doctor` reports such keys under
   `emptyKeys` with a warning. Comment the line out.
6. **Let the tooling create the file.** `browser4-cli doctor --fix` writes a commented
   template to `~/.browser4/config/conf-enabled/application-private.properties` (it never
   overwrites an existing file) and prints the path, so the location never has to be guessed.
   If the file is already there, edit it in place — `--fix` will not replace a half-filled
   copy left over from an earlier setup.

### "✓ LLM is configured" but every LLM command fails

The key is visible to the backend but rejected (wrong provider for that key, expired key,
or a base URL that does not serve the configured model). `doctor` shows the model and client
the backend built: `Active model: … (OpenAiChatModel)`. Compare it against the provider that
issued the key. Requests fail loudly in the backend log
(`browser4-cli doctor --verbose --log-filter "Chat"`).

### The key works in my shell but not in Browser4

The CLI only sends HTTP requests; the **backend process** calls the LLM. When the CLI
auto-starts the backend it inherits the CLI's environment, so export the key before the first
`browser4-cli` command of the session — or put it in
`~/.browser4/config/conf-enabled/application-private.properties` and restart the backend.

---

## 💡 Configuration Best Practices

1. 🔐 Use **environment variables** for credentials or sensitive values.
2. 📁 Use **configuration files** for structured or shared settings.
3. ⚡ Use **system properties** for quick runtime overrides.
4. 📝 Always **document changes** to ensure team transparency.
