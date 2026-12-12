# Agent 任务的浏览器通道选择

> 注（4.17.x 合并后，2026-12-03）：`discover` 的 CDP 行字段已改为 `PROFILE` / `AUTH` / `SESSION`，
> 旧的 `OWNERSHIP` / `MUTABILITY` / `SITE_AUTH` 是本文早期的字段名；主机级登录证据不再出现在 listing 里，
> 改用 `SESSION` + 当前页面判断。当前字段语义与决策顺序见 `skills/browser4-cli/SKILL.md` §2 与
> `skills/browser4-cli/references/attach.md`；下文涉及旧字段的段落保留为设计记录。
> `b4.batch` 已在 #661 移除；多步命令改用 `b4.run(args="batch --json", stdin=…)`，门禁按步检查。

> 适用范围：`agent run` 提交的 browsing 任务（`--coding` 任务豁免）。
> 说明对象：任务进入后如何选择浏览器通道、可选的全部启动决策、常见任务的正确选择。
> 最后核对：2026-12-02

## 1. 选择链路

```
任务进入
  └─ 引擎自动执行 browser4-cli discover（30s 命令超时 / 45s 硬上限，输出截断 6000 字符；
       托管会话探测 3s 上限，且 discover 不会启动/重启后端）
       └─ listing 写入 system prompt
            └─ 模型调用 b4.selectChannel(command, reason)   ← 唯一决策点
                 └─ 命令成功 → 门禁解锁
                      └─ b4.run / b4.batch 在选定通道上执行
```

四个环节都由引擎强制，不依赖模型“记得先探测”：

1. **环境自动收集。** 第一轮模型请求前，后端执行 `browser4-cli discover --no-recommend`（推荐块与提示词五层规则重复，不再注入），把 CDP 可连浏览器（逐行 `CDP: connected|unreachable`、端口、家族、`PROFILE`/`OWNERSHIP`/`MUTABILITY`、host 级 `SITE_AUTH`、已开页面）、浏览器家族清单、受管会话列表写进系统提示词（截断 6000 字符）。收集失败或超时只落一行 `environment unavailable: …`，任务继续；同一任务内结果缓存，失败也不重试；listing 在同一会话内另有 30 秒跨任务缓存（`attach`/`open`/`close` 时失效），连续任务复用，缓存命中记 `discoverMs=0`。托管会话探测默认 3 秒，可用 `BROWSER4_CLI_DISCOVER_SESSIONS_TIMEOUT_SECS`（1–30）调整。
2. **一次显式决策。** 模型用一次 `b4.selectChannel(command, reason)` 表达选择，`reason` 是审计记录。提示词要求按第 3 节的五层顺序判定；**任务原文点名的浏览器、端口、会话或窗口优先于 listing 末尾的推荐**，冲突时 `reason` 必须引用用户原话。
3. **门禁。** `b4.selectChannel` 成功前，`b4.run` / `b4.batch` 返回 `PERMISSION_DENIED | code=CHANNEL_NOT_SELECTED`；只放行只读探针（`discover`、`attach --list`、`list`、`status`、`version`、`help`、任意 `--help`）和 `close`。命令链（`;`、`&&`、`|`）与括号表达式按分隔符逐条判定，同样被拒。
4. **失败不解锁，且分级。** `attach` 失败（槽位占用、端口关闭）保持门禁关闭，CLI 错误原样返回并追加一行 `[channel-failure code=…]`（见 4.1），模型据此区分「可重试的技术失败」与「不可绕过的授权失败」。

补充规则：

- `attach` / `open` **只存在于 `b4.selectChannel`**；`b4.run` 中任何时候都返回 `COMMAND_NOT_ALLOWED`，`b4.batch` 也不能启动浏览器。
- 中途换浏览器：先 `close`（释放无名槽），再带新 `reason` 调一次 `b4.selectChannel`。
- 经 `coding.shell` 直接调 `browser4-cli …` 受同一套门禁约束（尽力而为：识别命令行与内联脚本体里的程序名，脚本文件内部看不到）。
- 关闭开关：`browser4.agent.channelSelection.enabled=false` 恢复旧行为（首个 `goto` 直接在无名槽拉起 headless Chrome）。
- `--resume` 会重走流程（通常是 `reuse`）。

## 2. 「启动浏览器」的全部决策选项

### 2.1 决策入口（`b4.selectChannel` 的 `command`）

可带全局 `-s <name>` 前缀。

| 形态 | 含义 | 新建进程 |
|---|---|---|
| `reuse` | 沿用任务被给定的会话，不 attach 也不 open | 否 |
| `attach --cdp <channel\|port\|host:port\|http\|ws>` | 接管已运行且开了调试端口的浏览器 | 否 |
| `attach --extension [channel]` | 经 Browser4 扩展接管日常浏览器（唯一能用默认 Profile 登录态的路径） | 否 |
| `open [flags] <url>` | 后端受管启动一个新浏览器 | 是 |

### 2.2 `open` 的选项

| 维度 | 取值 | 备注 |
|---|---|---|
| 内核 channel | `chrome`（默认）、`brave`、`ego-lite`、`cloakbrowser`；插件扩展 `lightpanda`、`moli`、`obscura` | 由 `BrowserBinaryResolverRegistry` 动态校验，CLI 不硬编码白名单；创建时固定 |
| 显示模式 | `--headless`（默认）/ `--headed` / `--display-mode GUI\|HEADLESS\|SUPERVISED` | 布尔与 capability 互斥；创建时固定，改需 `close` 或 `open --fresh` |
| profile 模式 | `DEFAULT`（共享）/ `SEQUENTIAL`（轮转池）/ `TEMPORARY`（一次性）/ `PROTOTYPE`；`SYSTEM_DEFAULT` 已弃用 | 隔离性与状态保留的取舍 |
| 会话槽 | 无名 DEFAULT（单例）/ `-s <name>`（独立 Profile、可并行）/ `SWARM`（仅 `swarm create`） | 并行任务必须用命名会话 |
| 其他开关 | `--fresh`、`--max-open-tabs <n>`、`--interact-level`、`--expect-url` | `--interact-level` 是主要的“少像机器人”旋钮 |

### 2.3 `attach` 的选项

| 项 | 支持值 |
|---|---|
| `--cdp` | channel 名（`chrome`、`msedge`、`ego-lite` 等）、裸端口、`host:port`、HTTP 地址、浏览器级 WebSocket |
| `--extension [channel]` | `chrome`/`chrome-beta`/`chrome-dev`/`chrome-canary`、`msedge` 同族；`ego-lite` 无扩展通道 |
| 互斥 | `--cdp` / `--extension` / `--endpoint` 三者互斥 |

### 2.4 硬约束

- SWARM 永远自启浏览器，不能 attach；`swarm create` 只接受 profile/display/并发相关参数。
- 显示模式与受管内核都在会话创建时固定；重连时给的标志会被忽略。
- 受管启动拒绝非受管名字（`msedge`、`chrome-canary`、Electron、云浏览器等），并提示改用 `attach --cdp`。
- attached 会话在浏览器失联时**不会**静默拉起新 Chrome，而是报 `SESSION_UNHEALTHY` 并要求重新 attach。
- `attach` 不会启动浏览器；目标未运行时直接失败。

## 3. 决策顺序与领域字段

### 3.1 五层优先级（取代原来的 max-tier）

按顺序判定，后面的规则**不得**覆盖前面的；效率永远不能换取授权：

| 层级 | 规则 | 效果 |
|---|---|---|
| 1 | 用户明确指定 | 严格使用指定通道；失败就报告失败，不得换用其它浏览器 |
| 2 | 授权 | 任务不需要用户登录态时，不得接管 `OWNERSHIP=user` 的日常浏览器 |
| 3 | 任务需求 | 已存在的登录、必须保活的页面状态、Profile 隔离、能力要求 |
| 4 | 资源复用 | 满足 1–3 的专用浏览器或健康受管会话 |
| 5 | 成本 | 进程与连接开销，仅在前四项满足后才考虑 |

原设计用 `max(资源创建, 授权)` 压成一个等级，会把「零成本但劫持日常浏览器」与「新进程但零干扰」排成同级，导致错误排序；拆成顺序判定后，安全约束与性能优化不再互相抵消。

### 3.2 `discover` 的领域字段

`discover` 不再输出单一 `AUTH` 等级，而是把三件独立的事分开报：

| 字段 | 含义 | 取值 |
|---|---|---|
| `CDP` | 端点是否应答（**逐行**） | `connected` / `unreachable`（进程还在、调试监听已死：仍列出以便诊断，但不能 attach，也不属于「连接失败可重试」） |
| `PROFILE` | 用的是哪个 Profile | `dedicated (custom)` / `daily (default)` / `(unknown)`；默认 profile 按平台根目录判定（Windows 反斜杠路径同样识别，Linux 的 `~/.config/google-chrome` 等也在判定内） |
| `OWNERSHIP` | 浏览器属于谁 | `automation` / `user` / `unknown` |
| `MUTABILITY` | 驱动它是否改动用户状态 | `read-write` / `read-write · user state` |
| `SITE_AUTH` | 已验证/已观察到的域名范围 | 该浏览器开着页面的 host 列表，最多 3 个 + 计数；没有页面时区分 `unknown (no page open)` 与 `unknown (endpoint did not answer)` |

关键语义：

- **`CDP: connected` 不代表任何站点已登录**，它只说明调试端点答话。
- **`SITE_AUTH: unknown` 不代表未登录**；open 页面是证据，不是登录证明。
- **`OWNERSHIP=unknown` 不等于 `automation`**，不得按专用浏览器对待。
- 已开页面的 URL 输出前去掉 query、fragment 与 userinfo（`open:` 行同样处理）。
- 登录状态只用低干扰方式获取：读取 listing 里的 open 页面，或直接执行任务观察跳转；**不得**为了探测登录态而导航、刷新或提交表单。

## 4. 失败分级与结构化决策记录

### 4.1 失败分级

`b4.selectChannel` 失败时，返回结果在 CLI 原始错误之后追加一行
`[channel-failure code=…] …`，错误分类由 CLI 输出推导，推导不出就是通用码而不是猜：

| 错误码 | 触发 | 处理 |
|---|---|---|
| `CDP_CONNECTION_FAILED` | 端口关闭、连接被拒、超时 | 重新 `discover`，重试**同一个**通道 |
| `CHANNEL_NOT_FOUND` | 未知 / 不支持的 channel | 重新探测，从新 listing 里选 |
| `RESOURCE_BUSY` | 无名槽被占 | 先 `close`，或改用命名会话 `-s <name>` |
| `AUTH_INSUFFICIENT` | 该浏览器没有通往登录的路径（如未装扩展 relay） | 改选已持有登录的通道，或如实报告不可达 |
| `AUTH_UNVERIFIED` | 登录态未知（**P1 验证引擎上线后才产出**，当前不会出现） | 低干扰验证；仍不可达就如实报告 |
| `CHANNEL_SELECTION_FAILED` | 其它 | 按错误修命令；门禁保持关闭 |

原则：**技术连接失败可以自动重试，授权失败不得绕过**。任务或用户点名 9222，就重试 9222，而不是改连 34265。

### 4.2 结构化决策记录

每次成功选择都会写一条稳定的 JSON 日志（`action` / `target` 由实际执行的命令解析得出，不是模型自述），并在任务自身的事件流里追加一条 `browser.channel.selected` 步骤：

```json
{"policyVersion":"1.0","taskId":"…","selection":{"action":"attach","target":"cdp:9222","command":"attach --cdp 9222","durationMs":640},"reason":"…","at":"…","discoverMs":1700}
```

```json
{"type":"browser.channel.selected","detail":{"policyVersion":"1.0","action":"attach","target":"cdp:9222","command":"attach --cdp 9222","reason":"…","at":"…","durationMs":640,"discoverMs":1700}}
```

`durationMs` 是选择命令本身的墙钟耗时（`reuse` 为 0），`discoverMs` 是该任务为环境预检实际付出的时间（缓存命中为 0）；两者都由运行时测量，不接受模型自述，便于观察预检预算与通道回归。

用途：事后审计、按通道统计成功率、策略回归测试。`reason` 保留自由文本，但不再作为唯一可分析字段；两个落点写入前都过 `SecretRedactor.redactProse`（模型可能转述用户原话里的 URL 参数或口令），事件流那一条由 runner 通过 `armChannelSelection` 的回调写入，因此 `agent trace` / 控制台能把它排在它所解释的浏览器命令旁边。

### 4.3 `reuse` 的无浏览器模式

`reuse` 不再是一个纯文本短路：它先执行只读 `session info`（后端只读
`agenticSession.boundDriver`，绝不调用 `getOrCreateBoundDriver()`）。若会话没有绑定浏览器，
任务进入 no-browser 模式，后续 `b4.run` 的浏览器命令在 CLI 子进程启动前就返回
`PERMISSION_DENIED | code=NO_BROWSER_REUSE`，不会惰性地拉起 headless Chrome。修复路径是重新
`b4.selectChannel(command="open …" / "attach …", reason=…)`；coding/file/webdb/swarm 与只读探针
仍可用。若探测不可用（旧 backend/CLI 或后端不可达），保持旧行为而不是把所有 `reuse` 都当成
无浏览器。

## 5. 常见任务的正确选择

| 常见任务 | 正确选择 | 理由 |
|---|---|---|
| 公开页面抓取、查价、搜索（无登录） | 有专用 CDP 浏览器 → `attach --cdp <port>`；否则 `open --headless` | 零/低干扰；此时 `attach --extension` 属于第 2 层禁止的劫持 |
| 需要用户登录态（后台、邮箱、订单） | 优先专用 CDP 浏览器或命名会话；登录只在日常浏览器时 → `attach --extension` | 先找登录已存在的位置，避免从零触发登录墙 |
| 已有 Browser4 会话登录过该站点 | `-s <name> goto <url>`（先 `reuse`） | Profile 持久；用 `goto` 而不是 `close` + `open` |
| 已知调试端口 / Electron / 云浏览器 / SSH 隧道 | `attach --cdp <端口或 URL>` | 明确端点最不容易绑错浏览器 |
| 批量、非交互、高吞吐 | `reuse` + `swarm create` → `swarm query`；轻量采集可指定 `--channel lightpanda\|moli` | SWARM 自管浏览器池；lightpanda / moli 是轻量采集内核，用低资源换吞吐、降低单页成本 |
| 规模化 `crawl` / 种子列表批量抓取 | `--channel lightpanda\|moli`（或后端 `-Dbrowser.channel=<name>`） | 无 Chromium/V8 包袱、单二进制、快启动，同等机器跑更多页面；moli 单进程一页需多进程横向扩展，lightpanda 未声明并发上限 |
| 首次登录 / 验证码 / 需要人操作 | `open --headed`（配 `-s <name>` 保住 Profile），随后 `state save` | 唯一需要用户在场时开窗的场景 |
| 被反爬拦截（CAPTCHA / challenge / 空 body） | `close` → 同 `-s` 下 `open --headed`，**只重试一次**并告知用户 | 再失败说明是 IP/指纹层面：转 attach、提高 `--interact-level` 或换受管内核 |
| 强反检测 / 指纹浏览器 | `attach --cdp` 到该浏览器（可配 `browser.stealth.enabled=false`），或 `open --channel ego-lite\|cloakbrowser` | 反检测由对方负责，避免叠加 Browser4 的 stealth 层 |
| 一次性干净抓取 | `open --headless --profile-mode TEMPORARY` | 用完即弃，不污染共享 Profile |
| 多任务并行 | 每任务一个 `-s <name>`，各自 `open`/`attach` | 无名槽是单例，并发会互相导航 |
| 纯文件/构建工作 | `--coding` | 不开浏览器，整段通道选择被豁免 |
| 任务原文点明端口、窗口或会话 | 严格照做，`reason` 引用用户原话 | 用户指令优先于 listing 末尾的推荐 |

一句话总结：**先看用户点名了什么，再问能不能动这台浏览器，然后看任务要什么，最后才谈复用和成本。**

## 5. 一个任务需要多个通道

门禁是**任务级**的，不是会话级：第一次 `selectChannel` 成功后，所有 `b4.run` / `b4.batch` 都放行，包括带 `-s <other>` 的命令。但 `attach` / `open` 在 `b4.run` 里永远被拒，所以每次换绑定仍要再调一次 `b4.selectChannel`；状态只保留最后一次的 `command + reason`，每次调用本身仍会在步骤流里留痕。

### 5.1 方式 A：单槽顺序切换

无名槽是单例，换之前必须先释放：

```bash
selectChannel("attach --extension chrome", reason="X 的私信登录在 Chrome")
b4.run("goto https://x.com/messages")          # 读消息
b4.run("close")                                # 释放无名槽；Chrome 进程仍在，驱动过的 tab 被移除
selectChannel("attach --extension msedge", reason="微博登录在 Edge，用户原文指定")
b4.run("goto https://weibo.com")               # 发微博
```

代价：`close` 断开 relay 并移除它驱动过的 tab；切回来要重新 attach（扩展若需人工确认会再弹一次，`BROWSER4_EXTENSION_TOKEN` 可免弹窗）。

### 5.2 方式 B：命名会话并存

每个通道一个 `-s` 槽，两个浏览器同时存活，适合来回读写：

```bash
selectChannel("-s x attach --extension chrome",     reason="…")
selectChannel("-s weibo attach --extension msedge", reason="…")
b4.run("-s x goto https://x.com/messages")
b4.run("-s weibo goto https://weibo.com")
b4.run("-s weibo fill e12 '…'")
```

三个硬约束：

1. **每条命令都要带 `-s <name>`** —— `selectChannel` 只负责绑定，不会给后续命令设置“当前会话”。
2. **`b4.batch` 不能带 `-s`**（CLI 在批处理里拒绝会话参数），命名会话只能逐条 `b4.run` 或用脚本驱动。
3. 每个 `-s` 是独立后端会话，`-s x close` 只拆这一个，另一个照常运行。

### 5.3 案例：X（Chrome 登录）→ 微博（Edge 登录）

用方式 B。两个都是 extension attach，需要两个浏览器各安装并授权一次扩展；Chrome 与 Edge 是两个 relay，互不冲突。先读后写，两边浏览器都保留，中途回 X 补读无需重连。若只有一台浏览器装了扩展，退回方式 A。

### 5.4 案例：Amazon 热卖 100 个微波炉（无头）→ 整理报告 → 发微博

阶段性换通道，推荐方式 A（爬取与发布不需要并存）：

```bash
1. selectChannel("open --headless https://www.amazon.com/Best-Sellers…",
                 reason="公开榜单页，无登录需求，无头避免打扰用户")
2. b4.run("crawl --seed-file urls.txt --depth 0 --sql @extract.sql -o products.csv")
3. 用 coding 工具整理报告（不碰浏览器）
4. b4.run("close")                              # 结束无头浏览器
5. selectChannel("attach --extension msedge", reason="发微博必须用 Edge 上已登录的账号")
6. b4.run("goto https://weibo.com")             # 填写并发布
```

`crawl` 默认用调用会话的浏览器抓取（`crawl --session` 可显式指定；`crawl --profile <dir>` 则自管浏览器，与 `--session` 互斥）。用 `--profile` 时第 1 步可选 `reuse`，但门禁仍需先满足。

### 5.5 常见坑

| 坑 | 说明 |
|---|---|
| 无名槽冲突 | `open --headless` 占着无名槽时，`attach --extension` 报 `An unnamed session already exists`；先 `close`，或第二个通道用 `-s` |
| 在 `b4.run` 里发 `attach` / `open` | 一定返回 `COMMAND_NOT_ALLOWED`，换绑只走 `selectChannel` |
| 命令链 | `goto a ; goto b` 被门禁整体拒绝；多步用 `b4.batch`（但 batch 不能带 `-s`） |
| `close` 语义随类型不同 | `open` 会话杀掉浏览器进程；attach 会话只断开并关掉它驱动的 tab |
| 频繁换通道的成本 | 每步都要 attach/审批；跨站点多阶段任务优先用命名会话 + `.b4scratch/` 驱动脚本串起来 |

## 6. 域名级登录验证引擎（P1 实现方案）

> **2026-12-03 更新**：4.17.x 合并后 `SITE_AUTH` 已移除，`AUTH` 列改为授权维度。本节旧的 `site_auth`、`browser.authProbe.*`、L0/L1 置信度与接口细节已由
> [20261203-login-verification-l0-l2.md](20261203-login-verification-l0-l2.md) 取代（登录态用 `verdict`，命令 `auth check`，配置 `browser.login.*`，
> 无绑定 driver 时不拉起）。本节保留为历史设计记录。

### 6.1 目标与不变量

目标：把 `SITE_AUTH` 从「某浏览器开着某个 host 的页面」升级为「该浏览器在目标 host 上**是否持有可用登录态**」的可信判定，供第 3 节第 3 层（任务需求）消费。

不变量（违反任何一条即视为实现错误）：

1. **不导航、不刷新、不提交表单、不截图**——只为验证登录态而改变页面状态，本身就是干扰。
2. **不读 cookie 值**：判定只用域名、cookies 名字、`Secure`/`HttpOnly`/过期时间；值不出浏览器内核，不进日志、不进提示词。
3. **不猜**：证据不足就返回 `unknown`，不得把 `unknown` 折成 `absent` 或 `verified`。
4. **可短路**：低干扰步骤已能定论时，不得执行更高干扰步骤。

### 6.2 判定模型

验证结果按 **(浏览器标识, Profile, host)** 三元组缓存，同时对同一 host 的多个浏览器分别成立。

```json
{
  "host": "x.com",
  "browser": { "sessionId": "default", "kind": "extension", "family": "chrome" },
  "verdict": "verified | absent | unknown",
  "confidence": "high | medium | low",
  "evidence": [
    { "kind": "cookie", "names": ["auth_token", "ct0"], "secure": true, "httpOnly": true },
    { "kind": "dom", "signal": "no-login-wall", "page": "/home" },
    { "kind": "fetch", "probe": "/i/api/1.1/account/settings.json", "status": 200 }
  ],
  "probe": "dom | cookie | fetch | none",
  "checkedAt": "2026-12-02T07:00:00Z",
  "source": "verify | cache | task-observation"
}
```

`verdict` 语义与现有 listing 严格一致：`absent` 才能说「没有登录」，`unknown` 只表示「没测出来」。

### 6.3 验证阶梯（低干扰优先，逐级短路）

| 级 | 手段 | 干扰 | 能得出的结论 |
|---|---|---|---|
| L0 | 读该 host 已打开页面的 DOM/标题：命中登录墙模式（复用 CLI 的 `is_login_wall_redirect` / `DEFAULT_LOGIN_WALL_PATTERNS` 判定，只读不导航） | 零请求 | 命中 → `absent`（medium）；页面正常 → 只能 `unknown`，不足以下结论 |
| L1 | `Network.getAllCookies` 按 host 后缀匹配（复用 `readAllCookiesViaCdp()`，managed 与 extension relay 都可用） | 零请求 | 目标域无任何会话 cookie → `absent`（high）；有 → `unknown`（medium，cookie 存在不等于有效） |
| L2 | 同源轻量探测：在该 host 已打开的页面里 `fetch(同源只读接口, {credentials:'include'})`，看 401/200 | 一次 GET | 200 → `verified`（high）；401/302→登录页 → `absent`（high） |
| L3 | 任务内观察：任务真正访问后，`goto` 的 `landed_on_login_wall` 事件回写结论 | 零额外请求 | 按到达页判定，作为最终真相 |

默认启用 L0–L2，L2 由 `browser.authProbe.fetchProbe` 控制（某些站点一次 GET 也会计费或触发风控）。L3 始终开。

判定表：

| cookie 罐 | L0 页面 | L2 探测 | verdict |
|---|---|---|---|
| 目标域无会话 cookie | — | 不执行 | `absent` / high |
| 有 | 命中登录墙 | 不执行 | `absent` / high |
| 有 | 正常 | 200 | `verified` / high |
| 有 | 正常 | 401/302 | `absent` / high |
| 有 | 正常 | 超时/不可用 | `unknown` / medium |

### 6.4 与通道选择的集成

顺序固定为 **绑定 → 验证 → 决策**，因为验证必须在某个具体浏览器上进行：

```text
任务需要登录
  └─ selectChannel(attach --cdp 9222)          # 绑定；低风险、可 close 回退
       └─ b4.run("auth check --url https://x.com/home")
            ├─ verified  → 继续任务，记录 siteAuth=verified
            ├─ absent    → close，考虑下一个通道（或 open --headed 让用户登录一次）
            └─ unknown   → 照常执行，用 L3 观察；不因"未知"就升级到更重的通道
```

三个实现要点：

1. **`auth check` 必须加进只读探针白名单**（`B4_CHANNEL_PROBE_COMMANDS`），否则门禁会把验证自己挡住——这是最容易漏的一处。
2. 验证结果回写到 `b4.selectChannel` 的结构化决策记录（`selection.siteAuth = {host, verdict, confidence, probe}`），审计时能看到「为什么选了这个通道」和「登录态当时是什么」。
3. `absent` + 任务确实需要登录 → 产出 `AUTH_INSUFFICIENT`（而不是静默换浏览器）；`unknown` → `AUTH_UNVERIFIED`。两者区分了「确认没有」与「没测出来」。

### 6.5 接口与落点

| 层 | 落点 | 说明 |
|---|---|---|
| 后端验证器 | `browser4-core/browser4-browser` 新增 `SiteAuthVerifier` | 复用 `Browser4WebDriver.readAllCookiesViaCdp()`；DOM/fetch 探测走 `invokeOnPage`，遵循 `randomDelayMillis` 与超时约定 |
| 工具暴露 | `WebDriver` 上新增 `@MCP` 方法 `site_auth`，前端别名 `browser_site_auth` | 走既有 dispatch 链，无需新 Controller |
| CLI 命令 | `auth check --url <url> [--session <name>] [--json]` | spaced 形式（`auth-check` 内部名），`Category::Browsers`，`batch_supported: false` |
| 客户端 CDP 浏览器 | 不新增 WS 依赖 | CLI 只有 HTTP 探测能力，未 attach 的第三方浏览器如实报 `unknown`；要验证就先 `attach --cdp`（本来就是低风险绑定） |

### 6.6 缓存与失效

- 键：`(sessionId 或 port+profileDir, host)`。
- TTL：`verified` 10 分钟、`absent` 5 分钟、`unknown` 1 分钟（短 TTL 避免把「刚登录成功」判成 absent）。
- 失效事件：`attach`、`open`、`close`、`state load`、`state save` 之后清空对应浏览器全部条目。
- 进程内单例 + 原子读写（与既有 SKILL 索引同样的并发约定）。

### 6.7 隐私与安全

- 结果只含 host、verdict、confidence、evidence 的**类别与 cookie 名字**；绝不输出值、`document.cookie` 内容或 localStorage 快照。
- 日志同样按上述白名单序列化；`reason` 与 `site_auth` 记录进审计前统一走 `SecretRedactor`。
- 探测请求只允许**同源只读 GET**；不跟随跨域跳转，不携带自定义头，避免把浏览器变成探测工具。

### 6.8 配置项（需同步登记 `docs/config.md`）

| key | 默认 | 作用 |
|---|---|---|
| `browser.authProbe.enabled` | `true` | 总开关；关闭后 `SITE_AUTH` 永远 `unknown` |
| `browser.authProbe.fetchProbe` | `true` | 是否允许 L2 同源 GET |
| `browser.authProbe.timeoutMs` | `3000` | 单次 L2 探测上限 |
| `browser.authProbe.ttlSeconds` | `600` | `verified` 结论的缓存时长（absent/unknown 按比例缩短） |
| `browser.authProbe.hosts` | 空 | 额外视为「有登录意义」的 host 后缀（如自有域） |

### 6.9 测试计划

| 层 | 内容 |
|---|---|
| 单元 | cookie 域匹配（后缀匹配、公共后缀防护、过期与 `Secure` 过滤）；阶梯短路（L1 定论时不触发 L2）；TTL 与失效事件；`unknown` 不被折叠 |
| 契约 | `SiteAuthVerifier` 在 managed 与 extension relay 两种 transport 下都能读 cookie（回归 `ClassCastException` 那类问题） |
| 夹具 | `browser4-tests/pulsar-tests-common/src/main/resources/static/b4/site-auth.html` + `/b4/site-auth/api/me`（按 cookie 返回 200/401） |
| e2e | `cargo test --test e2e -- --scenario=test_e2e_site_auth_*`：带 cookie → `verified`；清空 cookie → `absent`；探测超时 → `unknown` |

### 6.10 分阶段落地

| 阶段 | 内容 | 风险 |
|---|---|---|
| A | L1（cookie 域匹配）+ 缓存 + `auth check` 命令 + 探针白名单 | 低，只读、零请求 |
| B | L0（已开页面登录墙判定）与记录回写 | 低 |
| C | L2 同源探测（默认开、可关） | 中，站点侧有一次 GET |
| D | L3 观察回写 + 与 `AUTH_*` 失败码联动 | 低 |

## 7. 代码与文档出处

| 内容 | 位置 |
|---|---|
| 环境自动收集（超时、缓存、降级） | `browser4-agentic/src/main/kotlin/ai/platon/pulsar/agentic/agents/RobustBrowserAgent.kt` `collectBrowserEnvironment` |
| `discover` 调用的超时与字符上限 | `browser4-agentic/src/main/kotlin/ai/platon/pulsar/agentic/tools/builtin/B4CliToolExecutor.kt`（`CHANNEL_ENVIRONMENT_TIMEOUT_SECONDS` / `CHANNEL_ENVIRONMENT_MAX_CHARS`） |
| 通道选择提示词与优先级规则 | `browser4-agentic/src/main/kotlin/ai/platon/pulsar/agentic/agents/CliAgentPrompt.kt` `channelSelection` |
| `selectChannel` 执行、`reuse` 短路、成功才记录 | `browser4-agentic/src/main/kotlin/ai/platon/pulsar/agentic/tools/builtin/B4CliToolExecutor.kt` |
| 失败分级（`channelSelectionFailureAnnotation`）与决策记录（`channelSelectionRecord`） | 同上；门禁允许的只读探针集合见 `B4_CHANNEL_PROBE_COMMANDS` |
| `discover` 四段输出、逐行 `CDP`、`PROFILE/OWNERSHIP/MUTABILITY/SITE_AUTH` 与通道推荐 | `cli/browser4-cli/src/main.rs` `handle_discover` / `classify_cdp_profile` / `is_daily_browser_profile` / `cdp_status_label` / `site_auth_hosts` / `site_auth_label` / `emit_channel_recommendation`；`page_urls` 的清洗在 `daemon.rs` `page_url_without_query` / `strip_url_userinfo` |
| 面向用户/智能体的规则说明 | `skills/browser4-cli/references/agent.md` § Browser channel selection |
| 三轴决策矩阵与反检测升级 | `skills/browser4-cli/references/browser-modes.md` |
| attach 端点解析与 close 语义 | `skills/browser4-cli/references/attach.md` |
| `crawl` 用哪个浏览器抓取（`--session` / `--profile`） | `skills/browser4-cli/references/crawl.md` |
| cookie 读取（验证引擎 L1 的复用点，managed/extension 双通道） | `browser4-core/browser4-browser/.../Browser4WebDriver.kt` `readAllCookiesViaCdp` / `getCookies` |
| 登录墙模式（验证引擎 L0 的复用点） | `cli/browser4-cli/src/main.rs` `DEFAULT_LOGIN_WALL_PATTERNS` / `is_login_wall_redirect` |
| 只读探针白名单（`auth check` 必须登记在此） | `browser4-agentic/.../B4CliToolExecutor.kt` `B4_CHANNEL_PROBE_COMMANDS` |
| 优先级顺序与通道决策树 | `skills/browser4-cli/SKILL.md` §1–§2 |

## 8. 实施进度与遗留项（2026-12-03）

### 8.1 已交付

1. **环境预检**：首轮模型请求前跑一次 `discover --no-recommend`（30 s 命令截止、45 s 硬上限、6000 字符截断；托管会话段 3 s 超时，命令本身不启动/重启后端；成功 listing 在会话内复用 30 s，`attach`/`open`/`close` 失效），失败或超时降级为 `environment unavailable: …`，同一任务内缓存。
2. **门禁与决策工具**：`b4.selectChannel(command, reason)` 是唯一的绑定点；成功前 `b4.run` / `b4.batch` 只放行只读探针和 `close`；`attach` / `open` 在任何 `b4.run` 里都被拒；`reuse` 短路不起进程；选择命令 await 到超时结束，不升级为后台 job；失败按 `[channel-failure code=…]` 分级且不解锁。
3. **`discover` 领域字段**：逐行 `CDP: connected|unreachable`、`PROFILE` / `OWNERSHIP` / `MUTABILITY`（平台路径归一，Windows 反斜杠与 Linux XDG 都能识别）、host 级 `SITE_AUTH`（区分「没有页面」与「端点没答」）、每个浏览器最多打印 3 条 `open:` URL（SITE_AUTH 仍基于最多 5 条采集值，去 query / fragment / userinfo）；扩展列只对 Chrome/Edge 报「支持」，其余为 `n/a`；Edge 的 profile-relative 扩展路径可解析。
4. **决策记录**：成功后写一条 `browser.channel.selection` JSON 日志，并在任务自身事件流追加 `browser.channel.selected` 步骤（`policyVersion/action/target/command/reason/at`，`reason` 经 `SecretRedactor.redactProse`）；控制台 SSE、`agent run -i`、`agent supervise` 都能显示。
5. **提示词与文档**：五层优先级（用户点名 → 授权 → 任务需求 → 复用 → 成本）、`unknown` 不等同于未登录、失败码表与实现对齐；SKILL.md / quickstart / methodology / agent.md / attach.md / config.md 同步。
6. **测试稳定化**：并行测试对 `HOME`/`USERPROFILE` 的竞态加共享锁；AOT 探针失败时打印 probe 日志；新增 `AgentTaskEventSseSyncTest` 守卫「后端事件类型 ↔ 控制台 SSE 白名单」同步（唯一豁免 `skill.summarize`，它在终态 `task.done` 之后产生）。

### 8.2 验证（本机）

- Kotlin 定向：`B4CliChannelGuardTest` 36、`StatefulAgentRunnerTest` 51、`CliAgentPromptTest` 24、`B4CliToolExecutorTest` 15、`AgentTaskEventSseSyncTest` 2、`CodingAgentShellProductCliVetoTest` 9。
- Rust：`cargo test --bin browser4-cli` 2461 passed；`cargo test --test e2e -- --level EXTENDED --enable-all --scenario '*install*'` 13/13。
- 真机后端（DeepSeek key，工作树重建的 bundle）：AC-11 首步 `b4.selectChannel`、AC-12「用户点名端口优先」（`attach --cdp 31999`）、两条任务的 `browser.channel.selected` 可从 `GET /api/commands/{id}/events` 读出。
- 文档：`pwsh bin/skill-doc-lint.ps1 -Strict` → 61 files, 0 issues。

### 8.3 遗留项（按优先级）

| 优先级 | 事项 | 现状 / 需要什么 |
|---|---|---|
| P1 | 门禁作用域改为 run 级 | ✅ 已实现：`ChannelRunToken` 随任务 run 的协程上下文进入 `AgentToolCallLoop`，`ToolExecutionCoordinator` 传给 `AgentToolManager.execute`，`B4CliToolExecutor` 从协程上下文解析本 run 的状态；`AgentToolManager` 按 token 存 Map（无 token 的 chat/外部调用不受任务门禁影响）。`coding.shell` 的 CLI veto 也在 arming/clearing 时用该任务的 gate 重建并捕获，不再读共享 live 字段 |
| P1 | 授权规则的运行时校验 | `AUTH_UNVERIFIED`/`AUTH_INSUFFICIENT` 已可产出（`requireLogin`/`--require-login`，strict 拒绝）；「任务不需要登录却选 `AUTH=🟡` 浏览器」的 ownership 运行时拒绝仍需任务需求输入 |
| P1 | 跨任务按通道统计 | ✅ 已实现 `agent channels`（`browser_channel_stats`）：只读扫描 `<data>/agent/events/*.jsonl` 的 `browser.channel.selected`，按 action/target 聚合选择次数、登录 verdict 与平均 duration/discover；缺目录/坏行容错，不需要浏览器 |
| P1 | `reuse` 的「无浏览器执行模式」 | ✅ 已实现：`selectChannel(reuse)` 先跑只读 `session info`（只读 `boundDriver`，不 launch）；无绑定浏览器时任务进入 no-browser 模式，`b4.run` 的浏览器命令返回 `NO_BROWSER_REUSE` 且不启动 CLI/Chrome；`open`/`attach` 成功后清除该状态。coding/file/webdb/swarm 与只读探针不受影响 |
| P1 | 域名级登录验证引擎（L0–L2） | ✅ L0/L1/L2 已实现（`auth check`、`selectChannel.requireLogin`、strict）；核心/CLI/agent 真实浏览器 e2e 通过；`browser.login.probe.*` 配置与每 host 限流已实现 |
| P2 | Lease / 并发控制（Browser Resource Set） | ✅ 2026-12-04：`BrowserResourceLeaseRegistry` + `BrowserResourceLeases`（进程级）。每个 run 在选择时租用 `slot:<name>` 与 `attach` 的 `cdp:<host:port>` / `extension:<channel>` / `server:<url>`；另一 live run 持有同名资源时在**执行命令前**返回 `RESOURCE_BUSY` 并点名持有者。任务结束（`clearChannelSelection`）、成功 `close`、或 30 分钟无心跳（每工具调用续租）时释放。限制：租约只在同一个后端进程内生效，跨后端（多 JVM / 远程）无法协调 |
| P2 | 零页面 target 决策 | ✅ 2026-12-04：默认保持 `ENDPOINT_NO_PAGE_TARGETS` 拒绝（不静默改动用户的浏览器）；显式 `attach --create-tab` 才在端点里创建**唯一**一个空白页并绑定，`--extension`/裸 `--endpoint` 拒绝该 flag；响应新增 `createdTab`，`pageTargets` 仍是 attach 前的观测值 |
| P2 | tab 自愈真实链路 e2e | ✅ 2026-12-04：`test_e2e_attach_tab_self_heal_and_create_tab`（真 Chrome + 真后端）：外部关闭被驱动的 tab → 下一条命令自动重绑到同一浏览器的存活 tab；全部页面关闭 → `ENDPOINT_NO_PAGE_TARGETS` 且浏览器仍在；`attach --create-tab` 建页后可立即驱动 |
| — | 其它 | `AUTH_UNVERIFIED` 已产出；`skill.summarize` 永远不在 SSE 白名单内（终态后产生，设计使然） |

### 8.4 2026-12-04 补充（#15/#16/#18）

- **租约只保护选择点之后的资源**：`selectChannel`（含 `reuse`）在**命令执行前**获取租约，失败/`strictLogin` 拒绝/命令失败时只释放本次新租的资源，保留已记录选择仍持有的资源；`releaseExcept` 处理换绑。
- **心跳点**：`B4CliToolExecutor.callFunctionOn` 入口按 `ChannelRunToken` 续租（覆盖 `b4.wait` 这类不读门禁的调用），`resolveChannelState` 再按 state 续租一次（无 token 的直接调用路径）。
- **释放点**：`AgentToolManager.clearChannelSelection(taskId)`（任务 finally）、`b4.run("close")` 成功、陈旧回收（`CHANNEL_LEASE_STALE_AFTER_MS = 30 min`）。
- **为什么不做默认建页**：attach 的目标可能是用户的日常浏览器；创建可见 tab 是未请求的状态改动。`--create-tab` 把授权交还调用方，同时给 agent 一条不会再走进死路的恢复路径（拒绝文本里点名该 flag）。
- **e2e 夹具**：场景自己以 `--remote-debugging-port=<free>` 启动 headless Chrome（`external-cdp-chrome-<port>` profile），用 `PUT /json/new` / `/json/close/<id>` 扮演“另一个操作者”，因此关闭 tab 不经过 Browser4 自己的 `tab close`。

### 8.5 验证（2026-12-04，本机 Windows 工具宿主）

| 范围 | 结果 |
|---|---|
| Kotlin 定向（agentic） | 60/60（含 `BrowserResourceLeaseRegistryTest` 8、`B4CliChannelLeaseTest` 3、`B4CliChannelGuardTest` 46、`AgentToolManagerChannelSelectionTest` 3） |
| Kotlin 定向（rest） | 186/186（`CdpEndpointVerificationTest` 17、`PulsarSessionManagerTest` 55、`MCPToolControllerTest` 111、`AttachCreateTabFlagTest` 3） |
| 默认全量 JVM（根 pom 门禁范围） | 4581 tests, 0 failures / 0 errors |
| CI 等价 profile（`all-main-modules,all-test-modules`） | 4432 通过；另 11 个 `browser4-tests/browser4-rest-tests` 集成类因本机未启动 Docker 应用而报 Spring 上下文错误（`Ambiguous mapping: mockSiteController`），属于 TESTING.md 已注明的 “excludedGroups 是替换不是追加” 环境问题，与本次改动无关 |
| Rust 单测 | `cargo test --bin browser4-cli`：2484 passed / 4 ignored；`cargo test --lib`（nightly 同款）：1099 passed / 3 ignored |
| install / upgrade e2e 子集 | `--group=install` 17/17 通过（含 rc-hint、镜像回退、prefetch 脱离宿主进程树）；单独 `*install*` 13/13、`*upgrade*` 4/4 |
| 完整 CLI e2e | 256/260（98.1%）。通过项包含本轮新增的 `test_e2e_attach_tab_self_heal_and_create_tab`（真 Chrome/真后端，30/30 项步骤）以及 reuse/session-info、login 全链路 |
| skill-doc-lint `-Strict` | 62 files, 0 issues |
| 版本一致性（`node bin/version.mjs check`） | 全通过 |

e2e 的 4 个失败逐条定性（均与本次改动无关，且单独运行全部通过）：

1. `test_e2e_kill_all_no_running_processes`：该场景假定机器上没有 Browser4 后端，但全量运行中共享后端由本工具宿主的 `Win32_Process.Create`（高完整性）拉起，中完整性 CLI 无法停止它 → 退出 1。单独运行（无共享后端）通过。
2. `test_e2e_experience_web_roundtrip` / 3. `test_e2e_experience_real_web_smoke`：第 1 条的后遗症——共享后端已不可达，重建后端时 `Win32_Process.Create` 返回 8（资源不足）。两者单独运行分别 36 s / 26 s 通过。
4. `test_e2e_upgrade_shows_rc_hint`：负载相关的偶发失败（第一轮全量通过；第二轮在 260 场景末尾把 release metadata 请求超时成了 `/latest/download` 重定向，RC 标签因此未知）。单独运行、以及 `--group=install` 按注册顺序（17/17）均通过，故不是顺序泄漏。

另外修掉一个真实的 e2e 断言缺陷：`test_agent_run_mock_llm_async_then_result` 轮询 `processState`/`STATUS=COMPLETED`，而真实后端返回小写 `"status":"done"`（任务实际 7 s 已完成）。已改为接受真实 schema。

两个测试基础设施修正（仅测试代码）：

- 文件式 mock LLM 场景通过 `BROWSER4_SERVER_OPTS` 关闭异步任务标题（`browser4.agent.title.enabled=false`）：标题调用与主循环共享同一个“每调用消费一个文件”的脚本，属于第二个消费者，会让脚本错位/耗尽（`consumed 3 of 3 file(s)`）。标题是装饰性功能，副作用仅为任务行少一个标题。
- 上述 e2e 场景增加 `location.href` 断言（标题断言无法证明 rebind 落在存活 tab 的 URL 上）。