# agent.html 任务执行「询问用户」能力 — 文件级实施计划

- 仓库：`Browser4`（Branch `4.18.x`，基线 `0179861d13`）
- 状态：**计划稿，未实现**
- 上游调研结论：新增一个**阻塞式会合点**（每任务问题队列 + `system.askUser` 工具），其余复用现有事件流、状态信封、REST / CLI 呈现形态。实施时**不改** `AgentAccessPolicy`、`AccessApprovals`、MCP 传输与 Schema 版本。

---

## 0. 跨阶段统一约定

| 项 | 取值 |
|---|---|
| 工具名 | `system.askUser`（与 `system.taskComplete` / `system.skillDoc` 同域） |
| 参数 | `question: string`、`options?: string[]`、`allowFreeText?: boolean = true`、`timeoutSeconds?: number` |
| 返回（tool result 文本） | `answered: <answer>` / `not answered: timeout` / `not answered: task cancelled` / `rejected: a question is already pending` |
| 事件 | `question.asked` / `question.answered` / `question.expired`，`detail = {questionId, question, options, allowFreeText, expiresAt}` |
| 状态字段 | `pendingQuestion: {questionId, question, options, allowFreeText, askedAt, expiresAt}`，**不新增** `processState` 值 |
| 配置 | `browser4.agent.askUser.enabled=true`、`browser4.agent.askUser.defaultTimeoutSeconds=300` |
| 并发语义 | 每任务同时最多 1 个活跃问题；第二个请求直接返回 `rejected: …`，不排队 |
| 结束语义 | 任务终态时 `expirePending()`；迟到回答返回 409；重启后 pending 问题标 `expired`，任务按现有“中断”失败 |
| 授权语义 | 答案只是文本，**不产生 capability**；放宽权限仍只能走 `coding.requestAccess` |
| 持久化 | 仅状态行新增字段（JSONL 向后兼容），等待中的协程本身不持久化 |

---

## P0 后端闭环（agentic → agent-tools → rest）

### P0-1 新增文件

| 文件 | 内容 / 关键签名 |
|---|---|
| `browser4-agentic/src/main/kotlin/ai/platon/pulsar/agentic/tools/UserQuestions.kt` | 每任务问题队列（形态照 `AccessApprovals`，语义改为阻塞）<br>`enum class QuestionState { PENDING, ANSWERED, EXPIRED, CANCELLED }`<br>`enum class AnswerSource { CLI, WEB, MCP, TEST }`<br>`data class PendingQuestion(questionId, question, options, allowFreeText, askedAt, expiresAt)`<br>`data class UserQuestionResult(questionId, state, answer)`<br>`data class UserQuestionEvent(type, questionId, question, options, allowFreeText, answerPreview, source, at)`<br>`class UserQuestions(taskId, clock, defaultTimeoutSeconds)`<br>`@Volatile var observer: ((UserQuestionEvent) -> Unit)?`<br>`suspend fun ask(question, options, allowFreeText, timeoutSeconds): UserQuestionResult`<br>`fun answer(questionId: String?, text: String, source): AnswerOutcome`<br>`fun pending(): PendingQuestion?`<br>`fun expirePending(reason: String)` |
| `browser4-agentic/src/test/kotlin/.../tools/UserQuestionsTest.kt` | 见 P0-4 |
| `browser4-rest/src/main/kotlin/.../api/entities/CommandAnswerDtos.kt` | `data class CommandAnswerRequest(questionId: String? = null, val text: String = "")`<br>`data class CommandAnswerResponse(taskId, answered: Boolean, questionId: String?, reason: String?)` |
| `browser4-agentic/src/test/kotlin/.../tools/builtin/SystemToolExecutorAskUserTest.kt` | 见 P0-4 |
| `browser4-agent-tools/src/test/kotlin/.../agent/StatefulAgentRunnerQuestionTest.kt` | 见 P0-4 |
| `browser4-rest/src/test/kotlin/.../controller/CommandControllerAnswerTest.kt` | 见 P0-4 |

### P0-2 修改文件

| 文件 | 改动 |
|---|---|
| `browser4-agentic/src/main/kotlin/ai/platon/pulsar/agentic/tools/builtin/SystemToolExecutor.kt` | `toolSpecs` 增 `askUser` spec（domain `system`，`cliName = null`）；`callFunctionOn` 增 `askUser` 分支：取 `agentToolManager.userQuestions ?: 返回 "askUser is unavailable in this run"`，调用 `ask(...)` 并渲染结果 |
| `browser4-agentic/src/main/kotlin/ai/platon/pulsar/agentic/tools/AgentToolManager.kt` | 在 `accessApprovals` 旁加 `var userQuestions: UserQuestions?`；加 `fun installUserQuestions(q: UserQuestions)` / `fun clearUserQuestions()`（生命周期与 `applyAccessPolicy` / `resetAccessPolicy` 对齐） |
| `browser4-agent-tools/src/main/kotlin/ai/platon/pulsar/agentic/tools/advanced/agent/StatefulAgentRunner.kt` | ① 任务开始创建 `UserQuestions(taskId, …)` 并 `installUserQuestions`，`finally` 中 `expirePending()` + `clearUserQuestions()`；② `observer` 内 `recordStructuredEvent(type, detail)`（照 `accessApprovals.observer`）；③ 新增 `fun answerQuestion(questionId: String?, text: String): AnswerOutcome`、`fun pendingQuestion(): PendingQuestion?`（`inputLock` + `isDone` 拒绝）；④ 每次问题状态变化同步 `status.pendingQuestion` 与 `persistProgress` |
| `browser4-agent-tools/src/main/kotlin/ai/platon/pulsar/agentic/tools/advanced/agent/Models.kt` | `AgentTaskStatus` 加 `var pendingQuestion: PendingQuestion? = null`（默认值，旧 JSONL 可读） |
| `browser4-agent-tools/src/main/kotlin/ai/platon/pulsar/agentic/tools/advanced/agent/AgentTaskEvents.kt` | 增 `TYPE_QUESTION_ASKED/ANSWERED/EXPIRED`，`SCHEMA_VERSION` 不变 |
| `browser4-agentic/src/main/kotlin/ai/platon/pulsar/agentic/tools/TaskEnvelopes.kt` | `statusPayload` 增 `pendingQuestion`；`progressMessage` 增三个事件的摘要（`Question asked: …` / `Question answered` / `Question expired`） |
| `browser4-rest/src/main/kotlin/ai/platon/pulsar/rest/api/entities/CommandStatus.kt` | 加 `pendingQuestion` 字段并由 `toCommandStatus` 复制；`statusWord()` **不改** |
| `browser4-rest/src/main/kotlin/ai/platon/pulsar/agent/tool/UserCommandExecutor.kt` | `fun answerQuestion(taskId, questionId, text): AnswerOutcome`，跨 runner 查找（照 `sendInput`） |
| `browser4-rest/src/main/kotlin/ai/platon/pulsar/rest/api/controller/CommandController.kt` | `@PostMapping("/{id}/answer")`：404 未知任务 / 409 `questionId` 不匹配或已过期 / 400 空 `text` / 200 `CommandAnswerResponse` |
| `browser4-agentic/src/main/kotlin/ai/platon/pulsar/agentic/agents/CliAgentPrompt.kt` | 增提示词段：仅在真歧义 / 缺凭据 / 不可逆选择时问；一次一问；能假设就不问；`askUser` 不授予权限；问题必须可执行（带选项 / 期望格式） |
| `application.properties` | 两个新配置键（默认值见 §0） |

### P0-3 阶段内顺序

1. `UserQuestions.kt` + 单测（纯逻辑，先锁语义：超时 / 取消 / 迟到 / 重复）。
2. 契约面：`AgentTaskEvents` → `Models.pendingQuestion` → `TaskEnvelopes` → `CommandStatus`（一次编译通过）。
3. 工具面：`SystemToolExecutor` spec + `AgentToolManager` 槽位。
4. 运行面：`StatefulAgentRunner` 装配 / observer / answer / 终态 drain。
5. REST 面：`UserCommandExecutor.answerQuestion` → `CommandController` 路由。
6. 提示词。
7. 跑 P0 测试矩阵；确认 `agent status` 已能看到 `pendingQuestion`（不写 CLI 代码也可见，因为信封带了）。

### P0-4 测试矩阵

| 层级 | 用例 |
|---|---|
| Unit（`UserQuestionsTest`） | ① ask→answer 返回原文；② 超时返回 `EXPIRED` 并触发 `question.expired`；③ 已有 pending 时第二次 ask 返回 `rejected`；④ 未知 `questionId` 回答被拒；⑤ 已回答后再次回答被拒（幂等拒绝）；⑥ `expirePending` 后 answer 被拒；⑦ 外层协程 cancel → `CANCELLED` 且不泄漏 deferred；⑧ observer 事件顺序 `asked → answered` |
| Unit（`SystemToolExecutorAskUserTest`） | spec 出现在 `tools()` 且参数 schema 正确；`userQuestions == null` 时返回明确错误文本；答案文本原样进 `tool.result` |
| Integration（`StatefulAgentRunnerQuestionTest`，确定性，不依赖 LLM） | 直接 `AgentToolManager.execute(ToolCall("system","askUser",args))`：另一协程调用 `runner.answerQuestion` → 工具返回答案；任务 done 后 answer 被拒；终态后 `pendingQuestion == null`；JSONL 行含字段且旧行可读 |
| Contract（`CommandControllerAnswerTest`） | 200/400/404/409 四分支；`/status` 输出含 `pendingQuestion` 且 `statusWord` 仍为 `running` |
| 回归 | `mvn test -pl browser4-agentic,browser4-agent-tools,browser4-rest -am`；`CliEngineToolSetTest`（system 域自动进 core 集） |

### P0-5 需同步的闸门 / 金样

- `CliEngineToolSetTest`（工具集断言）
- `CommandControllerTest` / 状态信封快照（若对字段严格）
- `ToolSpecLintTest`（确认新 spec 走 lint 不被误判）
- `ToolDocGeneratorTest`：P0 无新 MCP 工具，但 `system` spec 若进入工具文档需重生成 `docs/mcp-tools.*`（先跑一次确认是否被覆盖）

---

## P1 CLI

### P1-1 新增文件

| 文件 | 内容 |
|---|---|
| `cli/browser4-cli/tests/e2e/scenarios/agent_ask_user.rs`（可选，EXTENDED） | 见 P1-4 |

### P1-2 修改文件

| 文件 | 改动 |
|---|---|
| `cli/browser4-cli/src/commands.rs` | 新增 `CommandDef { name: "agent-answer", category: Agent, tool_name_fn: "command_answer", tool_params_fn: \|tv\| { "id" ← taskId, "questionId", "text" } }`；`preferred_spaced_command_form` 加 `"agent-answer" => Some("agent answer")` |
| `cli/browser4-cli/src/main.rs` | 前缀重写无需改（`agent` 已泛化）；dispatch 加 `"agent-answer" => handle_agent_answer(...)`；新增 `handle_agent_answer`（**照 `handle_agent_cancel` 直接走 REST**，不绕 MCP）；`agent status` 渲染 `pendingQuestion`（问题文本 + `agent answer <id> --question <qid> "<text>"` 提示）；`--wait` / `--follow` 轮询检测到 pendingQuestion 时**只打印一次**提示并继续等；`friendly_agent_status` 保持原映射 |
| `cli/browser4-cli/src/http.rs` | 新增 `pub async fn answer_agent_question(client, base_url, task_id, question_id: Option<&str>, text) -> Result<AnswerOutcome, String>`；`pub async fn get_agent_pending_question(...) -> Result<Option<PendingQuestionView>, String>`（交互轮询用） |
| `cli/browser4-cli/src/agent_interactive.rs` | ① `poll_questions` 并入现有 ticker（与 `poll_access_requests` 同处）；② 新增事件渲染 `question.asked/answered/expired`；③ 有待答问题时 `prompt_text` 变 `ask>`（普通行仍视为 steer，避免歧义）；④ 新增 `/answer <text>` 内部命令；⑤ 状态行显示“等待回答” |
| `cli/browser4-cli/src/agent_supervise.rs` | 事件白名单加三类；面板行显示待答问题 + 操作提示（`agent answer`）；`question.answered` 后清除 |
| `cli/browser4-cli/src/help.rs`、`cli/browser4-cli/src/tips.rs` | `agent answer` 的帮助条目与一条“任务在等回答”提示 |

> CLI 的 `agent answer` 与交互式 `/answer` 都走 REST（与 `agent cancel` / `/input` 一致），**P3 才有 MCP 的 `command_answer`**；P1 不依赖 MCP 工具注册，可独立验证。

### P1-3 阶段内顺序

1. `commands.rs` 定义 + `preferred_spaced_command_form` + 单测（映射与重写）。
2. `http.rs` REST 调用。
3. `main.rs` dispatch + `agent status` 渲染 + `--wait` 提示。
4. `agent_interactive.rs` 轮询 / 渲染 / `/answer` / 提示符。
5. `agent_supervise.rs` 面板。
6. 帮助与 tip。

### P1-4 测试矩阵

| 层级 | 用例 |
|---|---|
| Unit（`commands.rs`） | `agent-answer` 参数映射（`taskId→id`、可选 `--question`、必填 text）；缺参报错文案 |
| Unit（`main.rs`） | `rewrite_prefixed_command(["agent","answer","abc","x"]) → "agent-answer"`；status 渲染含 `pendingQuestion` 行；`--wait` 只打印一次提示（可用纯函数断言） |
| Unit（`agent_interactive`） | 提示符在 pending / 非 pending 两态切换；`/answer` 解析；事件行格式 |
| e2e（`agent_ask_user`，EXTENDED / nightly） | 真实 LLM + 强约束 prompt（“必须调用一次 system.askUser 询问 name，随后继续”）：`agent run` 提交 → CLI 打印问题 → `agent answer` → 任务继续并完成；再加一条“无人回答 → 超时 → 任务明确结束”的负向用例 |
| e2e（不受 LLM 影响的部分） | `agent answer` 对**不存在 / 已完成**任务返回明确错误（可直接构造） |

> 说明：仓库内没有 fake LLM（无 `FakeChatModel` / `MockWebServer` 基建），所以“模型自愿提问”的真闭环只能放在 EXTENDED / nightly；确定性覆盖靠 P0 的 `AgentToolManager.execute` 集成测试。

### P1-5 需同步的闸门 / 金样

- `cargo test --bin browser4-cli`（commands / rewrite / status 单测）
- 既有 `agent_*` e2e 金样输出（新增提示行可能改变 stdout）→ 逐条更新
- `bin/test.ps1 cli`

---

## P2 网页（agent.html / agent.js / agent.css）

### P2-1 修改文件（无新增文件）

| 文件 | 改动 |
|---|---|
| `browser4-rest/src/main/resources/static/agent.js` | ① `SSE_EVENT_TYPES` 加 3 类；② `renderEvent` 分派；③ 新增 `renderQuestion(step)`（照 `renderAccess`）：问题文本 + 选项按钮 + 自由输入 + 倒计时 + 提交 → `POST /api/commands/{id}/answer`；④ `question.answered/expired` 把卡片置为只读 / 灰色；⑤ `?task=` 恢复时读 `status.pendingQuestion` 重建卡片；⑥ `finishTask` 清理可点状态；⑦ zh/en 两套字典 |
| `browser4-rest/src/main/resources/static/agent.css` | 问题卡片样式，复用现有设计令牌（无新增字面色值） |
| `browser4-rest/src/main/resources/static/agent.html` | 如需容器节点则加一个模板注释块；CSP 顺手补 `frame-ancestors 'none';`（见风险） |
| `browser4-rest/src/test/kotlin/.../controller/AgentConsolePageTest.kt` | 断言：三个事件类型已注册、`/answer` 路径、`renderQuestion` 存在、无 `innerHTML` 注入 |

### P2-2 阶段内顺序

1. 事件注册与渲染（先用伪造事件在页面上手测）。
2. 提交与只读态。
3. 刷新恢复（`/status.pendingQuestion`）。
4. i18n + CSS。
5. 契约测试。

### P2-3 测试矩阵

| 层级 | 用例 |
|---|---|
| Contract（`AgentConsolePageTest`） | 事件类型 / 端点 / 函数存在性与安全断言 |
| 浏览器手测（`docs-dev/dev-server.js`，bundle / source 两种加载） | 提问 → 选项点答 → 任务继续；自由输入；超时置灰；刷新恢复；任务结束清洁 |
| e2e | 复用 P1 的 `agent_ask_user`，把答案通道换成网页 `POST /answer`（浏览器自动化） |

### P2-4 需同步的闸门 / 金样

- `AgentConsolePageTest`
- 页面契约里的导入图 / `??` 合并结果（若测试校验）
- 运行时 bundle 内的 `agent.js` 副本（构建产物，不提交）

---

## P3 MCP / 文档 / 契约

### P3-1 修改文件

| 文件 | 改动 |
|---|---|
| `browser4-rest/src/main/kotlin/ai/platon/pulsar/agent/tool/CommandToolExecutor.kt` | 新增 `command.answer` 工具 spec（`taskId`, `questionId?`, `text`）+ `callFunctionOn` 分支 → `UserCommandExecutor.answerQuestion`；自定义域自动被 MCP 发现，无需别名 |
| `docs/mcp-tools.md` / `docs/mcp-tools.json` | **用生成器重生成**（不可手改） |
| `skills/browser4-cli/SKILL.md` | agent 章节增“提问 / 作答”流程与 `agent answer` |
| `skills/browser4-cli/references/agent.md`（或新增 `references/agent-questions.md`） | 事件、端点、无人值守策略、答案≠授权 |
| `docs/cli-reference.md` / `docs/cli-reference.zh.md` | `agent answer` 命令条目 |
| `docs/agent-permissions.md` | 明确 `askUser` 与 `requestAccess` 的边界 |
| `README.md` / `README.zh.md` | 能力列表（若列了 agent 能力） |
| `browser4-rest/src/test/kotlin/.../MCPToolControllerE2ETest.kt` | `command.answer` 往返；`command.status.pendingQuestion` |
| `docs-dev/copilot/`（可选） | 本次设计 / 验收记录（按仓库惯例存 AI 任务文档） |

### P3-2 测试矩阵

- Contract：`ToolDocGeneratorTest`（逐字节重生成）、`MCPToolControllerTest`（工具清单 / schema）、`MCPToolControllerE2ETest`（answer 往返）。
- Unit：`CommandToolExecutor` 参数映射。
- 文档：`docs/mcp-tools.*` 与新命令出现在 help / skill 中（可用现有 docs lint）。

### P3-3 需同步的闸门 / 金样

- `docs/mcp-tools.md`、`docs/mcp-tools.json`
- `MCPToolControllerTest` 工具数量 / 名称快照
- 文档更新规则要求的 7 处（README ×2、SKILL、references、cli README、help.rs、tips.rs）

---

## 端到端时序（验收标准）

```text
CLI/REST/网页 提交 command.run
  └─ runner 建 UserQuestions，装进 AgentToolManager
     └─ 模型调用 system.askUser
        ├─ 注册 pendingQuestion → 事件 question.asked → status.pendingQuestion
        ├─ await(deferred) ──┐（工具调用挂起，同轮后续工具等待）
        │                    │
用户/网页/MCP: POST /api/commands/{id}/answer {questionId,text}
        │                    │
        └─ answer() 校验 → 完成 deferred → 事件 question.answered
        └─ 工具返回 "answered: <text>" → 模型继续
超时/取消/任务结束 → question.expired + 工具返回 not answered
重启 → pending 标 expired，任务按现有中断语义失败
```

---

## 验收清单（对照 Definition of Done）

- [ ] P0 四层单测 / 集成测试全绿，`agent status` 可见 `pendingQuestion`
- [ ] P1 `cargo test --bin browser4-cli` 全绿，`agent answer` 与 `-i /answer` 可用，`--wait` 不静默干等
- [ ] P2 网页提问→作答→继续；刷新恢复；超时置灰；`AgentConsolePageTest` 全绿
- [ ] P3 `ToolDocGeneratorTest` 全绿（文档已重生成），`command.answer` 在 MCP 工具清单
- [ ] 负向：超时、取消、迟到回答、重复回答、已完成任务回答、无人值守均给出明确文案
- [ ] 无新增高噪日志；答案不进 WARN / INFO 明文（preview 截断）
- [ ] 安全：`askUser` 不绕过 `AccessApprovals`；`agent.html` 加 `frame-ancestors`

---

## 主要风险点

1. **会话串行锁**：`runMutex` 是每 session 一把，等待回答期间同 session 的新任务全部排队。网页端用户很可能在等待时再提交任务，需要 UI 明示“任务在等你回答”，否则会被当成卡死。
2. **线程占用**：`ToolExecutionCoordinator` 用 `runBlocking(Dispatchers.IO)` 桥接，长等待会占住一个 IO 线程；单次等待可接受，但要确认不与浏览器 / 工具并发争抢 IO 池（现有 `b4.run` 长任务已是同类先例）。
3. **无人值守挂起**：`agent run --wait` 默认 600s、CI e2e、`agent supervise` 都可能撞上“任务在等答案却没人能答”。必须有明确失败 / 提示路径，且 e2e 场景要新增“无人回答”用例。
4. **状态词扩散**：一旦想加 `waiting_input` 状态词，`TaskEnvelopes.STATUSES`、`statusWord()`、`friendly_agent_status`、agent.js 状态映射、supervise 面板全要改。建议不加（见 §0）。
5. **答案串号 / 迟到**：必须用 `questionId` 关联并在服务端校验；否则上一问的答案会打给下一问（网页多标签页尤其容易）。重复提交要幂等。
6. **重启语义**：等待中的协程随进程消失，pending 问题必须显式过期并让任务失败，不能留下“可回答但永远没人接”的 REST 视图。
7. **安全边界**：`agent.html` 的 CSP **没有 `frame-ancestors`**，任何站点都能把它嵌进 iframe，诱导用户点“回答”来左右任务（点击劫持）。回答虽不授予 capability，但可能让 agent 执行用户本不愿的路径；建议顺手加 `frame-ancestors 'none'`，并保持“无鉴权 = 本机信任边界”的既有说明。
8. **提示词行为**：模型可能把 `askUser` 当聊天窗口反复提问，导致任务变慢 / 变贵。需要“一次一问 + 能假设就别问 + 问题必须可执行”的硬约束，并配一个真实任务的回归用例。
9. **契约闸门**：`ToolDocGeneratorTest`（逐字节）、`AgentConsolePageTest`、`CliEngineToolSetTest`、Rust e2e 金样输出都会因新增工具 / 事件 / 文案而失败，必须同步更新——这是最容易“实现完了但门禁红”的地方。
10. **测试成本**：真正的验证需要真实浏览器 e2e（提问 → 网页作答 → 任务继续、超时、取消、重启、无人值守五条路径），不能只靠单测；仓库内无 fake LLM，确定性覆盖需依赖 P0 的 `AgentToolManager.execute` 集成测试。

---

## 建议落地顺序

1. **P0 后端闭环**：问题队列 + 工具 + runner + REST + 事件，用 REST 手工作答验证阻塞 / 超时 / 取消 / 重启四条语义。
2. **P1 CLI**：`agent answer` 与 `-i /answer`，CLI 是现有调试与无人值守的主通道，也是 e2e 最容易自动化的通道。
3. **P2 网页**：复用 `access.requested` 的渲染形态。
4. **P3 MCP 工具 + 文档重生成 + 技能文档**。
5. 全程用“提问 → 作答 → 继续”的真实任务做验收，并补一条“无人回答 → 明确失败”的负向用例。
