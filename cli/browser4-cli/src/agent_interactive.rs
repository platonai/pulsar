//! Live following (`agent run --follow`) and the interactive session
//! (`agent run -i`).
//!
//! Both modes render the same data source: the backend's per-task step log
//! (`GET /api/commands/{id}/events`), polled with a sequence cursor
//! (`?after=<nextSeq>`). The cursor model is deliberate — it reconnects
//! naturally, survives a proxy that buffers responses, needs no stream parsing
//! on the client, and degrades cleanly: a backend that predates the endpoint
//! answers 404, and the follower falls back to status polling (the old
//! `agent run --wait` behaviour) instead of failing.
//!
//! The interactive session keeps the SAME task running while the user types:
//! a line entered while a task is in flight is sent to
//! `POST /api/commands/{id}/input` and injected into the agent at its next
//! model round-trip, rather than queued as a second task.
//!
//! Nothing here is allowed to change the default `agent run` behaviour: adding
//! events must be invisible unless `--follow` / `--ndjson` / `-i` is passed.

use std::collections::HashSet;
use std::io::{self, BufRead, IsTerminal, Read};
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::Client;
use serde_json::{json, Value};

#[path = "line_editor.rs"]
mod line_editor;

use line_editor::{Console, Input};

use crate::http::{
    cancel_command_task, get_agent_access_view, get_agent_access_view_with_timeout,
    get_command_events, get_command_goal, get_command_result, get_command_stats,
    get_command_status, post_agent_access_decision, post_command_answer, post_command_goal, send_command_input,
};
use crate::agent_goal;

/// How often a running task's pending access requests are polled.
const ACCESS_POLL_INTERVAL: Duration = Duration::from_millis(2_500);

/// Budget of that poll — and of the one taken when a task ends: a display
/// convenience never waits on a slow backend.
const ACCESS_POLL_TIMEOUT: Duration = Duration::from_millis(1_500);

/// How often the follower asks for new events while a task is running.
const EVENT_POLL_INTERVAL: Duration = Duration::from_millis(400);

/// How often the status fallback polls (an events-less backend).
const STATUS_POLL_INTERVAL: Duration = Duration::from_millis(1000);

/// Page size requested from the events endpoint — also the ceiling the follower
/// backs off to after narrowing a page to isolate an unreadable step.
const EVENTS_PAGE_LIMIT: usize = 200;

/// How long a follower tolerates consecutive transport failures before giving
/// up.
///
/// A time window, not an attempt count: the case that matters is a backend
/// restart (JVM + Spring take 10–30 s). A 30-attempt counter at the 400 ms poll
/// interval gave up after ~12 s and aborted a `--follow` the user explicitly
/// asked for; five minutes covers a restart with room to spare while still
/// terminating a genuinely dead backend.
const TRANSIENT_FAILURE_WINDOW: Duration = Duration::from_secs(300);

/// Timeout of the one liveness probe taken when that window expires.
const HEALTH_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// What a health probe says about a backend the follower can no longer poll.
///
/// The give-up message used to claim "the task itself may still be running" no matter
/// why polling failed — which is exactly wrong when the backend process is gone (the
/// task died with it) and only half right when the server is fine and the task is stuck.
/// One cheap probe of `/actuator/health` at the moment of giving up separates the two.
/// [Unknown] exists for the residual case — an error that is neither a refused connection
/// nor a timeout proves nothing, and guessing there would be worse than the generic wording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackendLiveness {
    /// The port answered HTTP: the server is up, so the task (or the endpoint) is the problem.
    Up,
    /// Nothing served the request: the process exited, is restarting, or is wedged.
    Down,
    /// The probe failed in a way that proves nothing about the server — do not claim a cause.
    Unknown,
}

/// Ask `/actuator/health` whether anything is still serving.
///
/// Called only when the transient-failure window is about to expire, so it costs one
/// request per give-up rather than one per failed poll. Any HTTP answer counts as [Up]:
/// a 503 from a starting Spring context still proves a process owns the port, which is
/// the distinction that matters here (a task cannot outlive its backend).
///
/// A timeout counts as [Down], not as "unknown": a healthy backend answers this endpoint
/// in milliseconds, so a 2 s timeout after five minutes of failed polling means it is not
/// serving — exited, restarting, or wedged. Windows reserves ranges of ephemeral ports and
/// silently drops SYNs to them, so "connection refused" cannot be relied on to mean "dead".
async fn probe_backend_liveness(client: &Client, base_url: &str) -> BackendLiveness {
    let url = format!("{}/actuator/health", base_url.trim_end_matches('/'));
    match client.get(&url).timeout(HEALTH_PROBE_TIMEOUT).send().await {
        Ok(_) => BackendLiveness::Up,
        // A connect failure or a timeout both mean nothing served the request. Only an
        // error that is neither (a TLS/handshake/proxy failure) leaves the cause unknown.
        Err(error) if error.is_connect() || error.is_timeout() => BackendLiveness::Down,
        Err(_) => BackendLiveness::Unknown,
    }
}

/// The message a follower reports when its failure window expires.
///
/// The reason is appended instead of replacing the original error: an operator needs
/// both "what failed" and "whether the backend is gone".
fn give_up_message(
    task_id: &str,
    failing_for: Duration,
    error: &str,
    liveness: BackendLiveness,
) -> String {
    let cause = match liveness {
        BackendLiveness::Up => format!(
            " (the backend still answers /actuator/health, so the server is up and the task or \
             this endpoint is the problem — 'agent status {}' reports it)",
            task_id
        ),
        BackendLiveness::Down => " (the backend is not serving any more: it exited, is restarting, \
                                  or is wedged, and a task cannot outlive it — run \
                                  'browser4-cli status' and read the backend log before retrying)"
            .to_string(),
        BackendLiveness::Unknown => format!(
            " (the task itself may still be running — 'agent status {}' reports it)",
            task_id
        ),
    };
    format!(
        "giving up on task {} after {}s without a usable response: {}{}",
        task_id,
        failing_for.as_secs(),
        error,
        cause
    )
}

/// Upper bound on a rendered tool-call argument preview.
const TOOL_ARGS_PREVIEW: usize = 120;

/// Upper bound on a rendered model-text line.
const MODEL_TEXT_PREVIEW: usize = 200;

/// Upper bound on a rendered tool-result preview (failures only).
const RESULT_PREVIEW: usize = 240;

/// A tool slower than this gets a completion line even when it succeeded.
const SLOW_TOOL_MS: i64 = 2_000;

/// Silence before a liveness line.
///
/// One slow tool (a `b4.run` that takes three minutes) used to look exactly like
/// a hang: the live view printed nothing at all in between (format plan P1-3).
const HEARTBEAT_SILENCE: Duration = Duration::from_secs(30);

/// Minimum spacing between two liveness lines.
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);

/// How many per-tool call counts `/stats` lists.
const TOP_TOOLS: usize = 5;

// ---------------------------------------------------------------------------
// Event payloads
// ---------------------------------------------------------------------------

/// One step of a task as served by `GET /api/commands/{id}/events`.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct TaskEvent {
    pub(crate) seq: u64,
    pub(crate) kind: String,
    pub(crate) epoch_millis: i64,
    pub(crate) tool: Option<String>,
    pub(crate) arguments: Option<String>,
    pub(crate) ok: Option<bool>,
    pub(crate) duration_ms: Option<i64>,
    pub(crate) text: Option<String>,
    pub(crate) turn: Option<i64>,
    /// Provider-reported tokens of one model request (`run.usage` steps).
    pub(crate) input_tokens: Option<u64>,
    pub(crate) output_tokens: Option<u64>,
    pub(crate) total_tokens: Option<u64>,
    /// Prompt tokens the provider served from its prompt cache, when it reported
    /// cache details (`None` = unknown, which is not the same as 0).
    pub(crate) cached_input_tokens: Option<u64>,
    /// Prompt tokens the request wrote into the provider prompt cache
    /// (Anthropic-style APIs; `None` = unreported).
    pub(crate) cache_write_input_tokens: Option<u64>,
    /// The run's effective token budget (`run.usage` steps; 0 = unlimited).
    pub(crate) budget_tokens: Option<u64>,
    /// Tokens consumed by the run so far, this request included.
    pub(crate) cumulative_tokens: Option<u64>,
    /// Machine-readable failure reason (`task.failed`/`task.cancelled` steps).
    pub(crate) error_code: Option<String>,
    /// Whether `agent run --resume <id>` can continue the task.
    pub(crate) resumable: Option<bool>,
    /// The id shared by a tool call and its result (`tool.call`/`tool.result`).
    ///
    /// The exact pairing key. The line numbering still falls back to the
    /// name heuristic when a backend does not send it.
    pub(crate) call_id: Option<String>,
    /// Structured payload of a decision step (`gate.evaluated`, `verify.verdict`,
    /// `repair.round`, `nudge`, `isolation.merge`, …).
    ///
    /// Held as raw JSON so `--ndjson` can forward it unchanged, and so the
    /// renderer can pull one field (a violation count, a repair round) without a
    /// typed struct per event.
    pub(crate) detail: Option<Value>,
    /// Version of the backend's event model (absent on rows written before it).
    pub(crate) schema_version: Option<i64>,
    /// Cumulative file mutations of the run as of this step (`round.start`; gauge).
    pub(crate) mutations: Option<u64>,
    /// Consecutive coding rounds without a mutation (`round.start`; gauge).
    pub(crate) read_only_rounds: Option<i64>,
}

impl TaskEvent {
    /// The NDJSON form of this event (`--ndjson`, and the interactive session's
    /// machine-readable lines).
    fn to_json(&self, task_id: &str) -> Value {
        let mut obj = json!({
            "taskId": task_id,
            "seq": self.seq,
            "type": self.kind,
            "epochMillis": self.epoch_millis,
        });
        if let Some(tool) = &self.tool {
            obj["tool"] = json!(tool);
        }
        if let Some(arguments) = &self.arguments {
            obj["arguments"] = json!(arguments);
        }
        if let Some(ok) = self.ok {
            obj["ok"] = json!(ok);
        }
        if let Some(duration_ms) = self.duration_ms {
            obj["durationMs"] = json!(duration_ms);
        }
        if let Some(text) = &self.text {
            obj["text"] = json!(text);
        }
        if let Some(turn) = self.turn {
            obj["turn"] = json!(turn);
        }
        if let Some(tokens) = self.input_tokens {
            obj["inputTokens"] = json!(tokens);
        }
        if let Some(tokens) = self.output_tokens {
            obj["outputTokens"] = json!(tokens);
        }
        if let Some(tokens) = self.total_tokens {
            obj["totalTokens"] = json!(tokens);
        }
        // Prompt-cache breakdown: machine consumers get "how much of this prompt
        // was served from cache" without re-deriving it from provider logs.
        if let Some(tokens) = self.cached_input_tokens {
            obj["cachedInputTokens"] = json!(tokens);
        }
        if let Some(tokens) = self.cache_write_input_tokens {
            obj["cacheWriteInputTokens"] = json!(tokens);
        }
        // Budget visibility for machine consumers: `--ndjson` must answer "how
        // close to the abort are we" without a second call.
        if let Some(budget) = self.budget_tokens {
            obj["effectiveTokenBudget"] = json!(budget);
        }
        if let Some(tokens) = self.cumulative_tokens {
            obj["cumulativeTokens"] = json!(tokens);
        }
        if let Some(code) = &self.error_code {
            obj["errorCode"] = json!(code);
        }
        if let Some(resumable) = self.resumable {
            obj["resumable"] = json!(resumable);
        }
        // Supervision fields (issue #652): `--ndjson` is the machine view, so the
        // decision payload, the call pairing key and the progress gauges must survive
        // the trip unchanged — a follower that only sees tool names cannot tell two
        // parallel calls apart, and one that only sees counters cannot see the gate.
        if let Some(call_id) = &self.call_id {
            obj["callId"] = json!(call_id);
        }
        if let Some(detail) = &self.detail {
            obj["detail"] = detail.clone();
        }
        if let Some(version) = self.schema_version {
            obj["schemaVersion"] = json!(version);
        }
        if let Some(mutations) = self.mutations {
            obj["mutations"] = json!(mutations);
        }
        if let Some(rounds) = self.read_only_rounds {
            obj["readOnlyRounds"] = json!(rounds);
        }
        obj
    }

    /// One line naming the step, for `/status`.
    ///
    /// `None` for the steps that do not describe work (`round.start`, the
    /// terminal events): `/status` answers "what is it doing", not "how is the
    /// loop structured".
    fn status_label(&self) -> Option<String> {
        match self.kind.as_str() {
            "tool.call" => {
                let tool = self.tool.as_deref().unwrap_or("tool");
                let args = self
                    .arguments
                    .as_deref()
                    .map(format_tool_arguments)
                    .unwrap_or_default();
                Some(format!("{tool}{args}"))
            }
            "tool.result" => {
                let tool = self.tool.as_deref().unwrap_or("tool");
                let verdict = if self.ok == Some(false) { "failed" } else { "ok" };
                Some(format!("{tool} {verdict}"))
            }
            "model.text" => self.text.as_deref().map(|text| truncate(text, 80)),
            "steer" => Some("steering delivered".to_string()),
            "follow_up" => Some("follow-up delivered".to_string()),
            _ => None,
        }
    }
}

/// One page of the step log.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct EventsPage {
    pub(crate) status: String,
    pub(crate) done: bool,
    pub(crate) next_seq: u64,
    pub(crate) events: Vec<TaskEvent>,
    /// Seq of the oldest step the backend still retains (0 = empty/unknown).
    pub(crate) first_retained_seq: u64,
    /// Steps the backend evicted from its bounded buffer over the log's lifetime.
    pub(crate) dropped: u64,
    /// True when our cursor had fallen behind the retained window: the page is a
    /// tail, not a continuation, so steps were missed rather than never produced.
    pub(crate) resynced: bool,
}

/// Parse a `GET /api/commands/{id}/events` body.
///
/// Every field is optional on purpose: a follower must keep working against a
/// backend that adds or drops fields, and a malformed page is retried (the
/// cursor is unchanged) instead of killing the session. A page that stays
/// malformed is handled by [`TaskFollower::recover_unparseable_page`], which
/// narrows the page and finally steps over the one unreadable step.
pub(crate) fn parse_events_page(body: &str) -> Result<EventsPage, String> {
    let value: Value = serde_json::from_str(body)
        .map_err(|e| format!("could not parse the events response as JSON: {e}"))?;

    let mut page = EventsPage {
        status: value
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("running")
            .to_string(),
        done: value.get("done").and_then(|v| v.as_bool()).unwrap_or(false),
        next_seq: value.get("nextSeq").and_then(|v| v.as_u64()).unwrap_or(0),
        events: Vec::new(),
        first_retained_seq: value
            .get("firstRetainedSeq")
            .and_then(|v| v.as_u64())
            .unwrap_or(0),
        dropped: value.get("dropped").and_then(|v| v.as_u64()).unwrap_or(0),
        resynced: value
            .get("resynced")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    };

    for item in value
        .get("events")
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let Some(kind) = item.get("type").and_then(|v| v.as_str()) else {
            continue;
        };
        page.events.push(TaskEvent {
            seq: item.get("seq").and_then(|v| v.as_u64()).unwrap_or(0),
            kind: kind.to_string(),
            epoch_millis: item
                .get("epochMillis")
                .and_then(|v| v.as_i64())
                .unwrap_or(0),
            tool: string_field(item, "tool"),
            arguments: string_field(item, "arguments"),
            ok: item.get("ok").and_then(|v| v.as_bool()),
            duration_ms: item.get("durationMs").and_then(|v| v.as_i64()),
            text: string_field(item, "text"),
            turn: item.get("turn").and_then(|v| v.as_i64()),
            input_tokens: item.get("inputTokens").and_then(|v| v.as_u64()),
            output_tokens: item.get("outputTokens").and_then(|v| v.as_u64()),
            total_tokens: item.get("totalTokens").and_then(|v| v.as_u64()),
            cached_input_tokens: item.get("cachedInputTokens").and_then(|v| v.as_u64()),
            cache_write_input_tokens: item
                .get("cacheWriteInputTokens")
                .and_then(|v| v.as_u64()),
            budget_tokens: item
                .get("effectiveTokenBudget")
                .and_then(|v| v.as_u64())
                .or_else(|| item.get("budgetTokens").and_then(|v| v.as_u64())),
            cumulative_tokens: item.get("cumulativeTokens").and_then(|v| v.as_u64()),
            error_code: string_field(item, "errorCode"),
            resumable: item.get("resumable").and_then(|v| v.as_bool()),
            call_id: string_field(item, "callId"),
            detail: item.get("detail").filter(|v| !v.is_null()).cloned(),
            schema_version: item.get("schemaVersion").and_then(|v| v.as_i64()),
            mutations: item.get("mutations").and_then(|v| v.as_u64()),
            read_only_rounds: item.get("readOnlyRounds").and_then(|v| v.as_i64()),
        });
    }

    // An empty page must not rewind the caller's cursor.
    if page.next_seq == 0 {
        page.next_seq = page.events.last().map(|e| e.seq).unwrap_or(0);
    }

    Ok(page)
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
}

/// The cursor a page advertises even when the page is not valid JSON.
///
/// `nextSeq` is serialized **before** `events`, so a body broken inside one step
/// still carries a usable cursor. That is what lets the follower step over an
/// unreadable event instead of stalling on it forever. The scan is deliberately
/// narrow (the first `"nextSeq"` key and its digits) — it only has to survive a
/// body that a strict parser rejects, not arbitrary text.
fn parse_next_seq(body: &str) -> Option<u64> {
    const KEY: &str = "\"nextSeq\"";
    let rest = &body[body.find(KEY)? + KEY.len()..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start();
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// Progress of a task as read from the `command_status` envelope — the fallback
/// used when the backend has no `/events` endpoint.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct StatusProgress {
    done: bool,
    /// True when the envelope is the backend's "no such task" answer.
    ///
    /// An unknown id and a missing `/events` route both answer 404, so the
    /// follower must tell them apart before it claims the backend is old: a
    /// mistyped id would otherwise be reported as "no events endpoint, falling
    /// back" and then fail with a confusing reason.
    not_found: bool,
    word: String,
    message: Option<String>,
    tools: i64,
    /// Machine-readable failure reason, when the backend reports one.
    error_code: Option<String>,
    /// Whether `agent run --resume <id>` can continue the task.
    resumable: Option<bool>,
    /// The cache-miss token budget this run enforced (`effectiveTokenBudget`;
    /// `0` = unlimited), when the envelope reports one. Used to offer a
    /// "continue" with a doubled budget after a budget abort.
    effective_budget: Option<u64>,
}

fn parse_status_progress(body: &str) -> StatusProgress {
    let Ok(value) = serde_json::from_str::<Value>(&body) else {
        return StatusProgress {
            done: false,
            not_found: false,
            word: "running".to_string(),
            message: None,
            tools: 0,
            error_code: None,
            resumable: None,
            effective_budget: None,
        };
    };

    let word = value
        .get("status")
        .and_then(|v| v.as_str())
        .map(|s| s.to_lowercase())
        .or_else(|| {
            let process_state = value.get("processState").and_then(|v| v.as_str())?;
            Some(match process_state {
                "created" => "queued",
                "done" | "completed" => "done",
                "failed" | "error" => "failed",
                _ => "running",
            }
            .to_string())
        })
        .unwrap_or_else(|| "running".to_string());

    let done = matches!(word.as_str(), "done" | "failed" | "cancelled" | "completed")
        || value
            .get("isDone")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

    let message = value
        .get("error")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| value.get("message").and_then(|v| v.as_str()))
        .or_else(|| value.get("failureReason").and_then(|v| v.as_str()))
        .map(str::to_string);

    let tools = value
        .get("processed")
        .and_then(|v| v.as_i64())
        .or_else(|| value.get("toolExecutions").and_then(|v| v.as_i64()))
        .unwrap_or(0);

    // Failure semantics travel with the status envelope (`errorCode`/`resumable`,
    // added by the backend in 4.15.2). They let the terminal NDJSON event answer
    // "why did it fail and can I resume it" exactly like the streamed
    // `task.failed` step does.
    let error_code = value
        .get("errorCode")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let resumable = value.get("resumable").and_then(|v| v.as_bool());

    // The run's effective cache-miss budget. It rides the status envelope (and
    // `agent result --json`); a nested `details` object is the legacy shape.
    let effective_budget = value
        .get("effectiveTokenBudget")
        .and_then(|v| v.as_u64())
        .or_else(|| {
            value
                .get("details")
                .and_then(|details| details.get("effectiveTokenBudget"))
                .and_then(|v| v.as_u64())
        });

    // The backend answers an unknown id with `statusCode: 404` and a message
    // naming the id; a missing ROUTE (an older backend) has no such envelope.
    let status_code = value.get("statusCode").and_then(|v| v.as_i64()).unwrap_or(0);
    let not_found = status_code == 404
        || message.as_deref().is_some_and(|text| {
            let lower = text.to_lowercase();
            lower.contains("no task found") || lower.contains("no agent task found")
        });

    StatusProgress {
        done,
        not_found,
        word,
        message,
        tools,
        error_code,
        resumable,
        effective_budget,
    }
}

// ---------------------------------------------------------------------------
// Run statistics (`/stats`)
// ---------------------------------------------------------------------------

/// Aggregate counters of one run — how many LLM calls, tool calls and tokens it
/// took.
///
/// Two sources feed this: the backend's authoritative counters
/// (`GET /api/commands/{id}/stats`, which counts every step even after it fell
/// out of the bounded event log) and, against an older backend, the steps this
/// session observed itself ([RunStats::observe]). The verdict whether a report is
/// local is carried by [TaskStatsReport::local], never inferred from the numbers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RunStats {
    /// Outer agent rounds (`round.start` steps).
    pub(crate) rounds: u64,
    /// Successful model requests (`run.usage` steps): one per LLM API call.
    pub(crate) model_requests: u64,
    pub(crate) tool_calls: u64,
    pub(crate) tool_failures: u64,
    pub(crate) steer_messages: u64,
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) total_tokens: u64,
    /// Prompt tokens served from the provider prompt cache, when reported.
    pub(crate) cached_input_tokens: u64,
    /// Prompt tokens written into the provider prompt cache, when reported.
    pub(crate) cache_write_input_tokens: u64,
    /// True when at least one model request reported cache details; `false`
    /// means the cache counters are unknown, not 0.
    pub(crate) cache_reported: bool,
    /// Every step the run emitted (retained plus evicted).
    pub(crate) events: u64,
    /// Steps evicted from the backend's bounded buffer.
    pub(crate) dropped_events: u64,
    /// Per-tool call counts, unordered until rendered.
    pub(crate) tool_counts: Vec<(String, u64)>,
}

impl RunStats {
    /// Count one observed step, mirroring the backend's aggregation so a local
    /// fallback report means the same thing as a served one.
    fn observe(&mut self, event: &TaskEvent) {
        self.events += 1;
        match event.kind.as_str() {
            "round.start" => self.rounds += 1,
            "tool.call" => {
                self.tool_calls += 1;
                let name = event
                    .tool
                    .as_deref()
                    .filter(|name| !name.is_empty())
                    .unwrap_or("unknown");
                match self.tool_counts.iter_mut().find(|(tool, _)| tool == name) {
                    Some(entry) => entry.1 += 1,
                    None => self.tool_counts.push((name.to_string(), 1)),
                }
            }
            "tool.result" => {
                if event.ok == Some(false) {
                    self.tool_failures += 1;
                }
            }
            "steer" => self.steer_messages += 1,
            "run.usage" => {
                self.model_requests += 1;
                let input = event.input_tokens.unwrap_or(0);
                let output = event.output_tokens.unwrap_or(0);
                self.input_tokens += input;
                self.output_tokens += output;
                self.total_tokens += event.total_tokens.unwrap_or(input + output);
                // Cache counters stay "unknown" unless a request reported them;
                // counting a missing value as zero would fake a 0% hit rate.
                if let Some(cached) = event.cached_input_tokens {
                    self.cached_input_tokens += cached;
                    self.cache_reported = true;
                }
                if let Some(written) = event.cache_write_input_tokens {
                    self.cache_write_input_tokens += written;
                    self.cache_reported = true;
                }
            }
            _ => {}
        }
    }

    /// True when the provider reported token counts at all.
    ///
    /// A run whose provider omits usage made [Self::model_requests] calls but its
    /// token numbers are *unknown* — a report must not claim "0 tokens".
    pub(crate) fn tokens_reported(&self) -> bool {
        self.input_tokens > 0 || self.output_tokens > 0 || self.total_tokens > 0
    }

    /// Share of the prompt served from the provider's prompt cache, `0.0..=1.0`.
    ///
    /// `None` when no model request reported cache details (an unknown cache is
    /// not a 0% hit rate) or when the run counted no prompt tokens.
    pub(crate) fn cache_hit_ratio(&self) -> Option<f64> {
        if self.cache_reported && self.input_tokens > 0 {
            Some(self.cached_input_tokens as f64 / self.input_tokens as f64)
        } else {
            None
        }
    }

    /// The most-called tools, highest count first (at most [TOP_TOOLS]).
    pub(crate) fn top_tools(&self, limit: usize) -> Vec<(String, u64)> {
        let mut tools = self.tool_counts.clone();
        tools.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        tools.truncate(limit);
        tools
    }

    /// The same counters as a JSON object (for `--json` in the interactive
    /// session).
    fn to_json(&self, local: bool) -> Value {
        let counts: serde_json::Map<String, Value> = self
            .tool_counts
            .iter()
            .map(|(tool, count)| (tool.clone(), json!(count)))
            .collect();
        json!({
            "rounds": self.rounds,
            "modelRequests": self.model_requests,
            "toolCalls": self.tool_calls,
            "toolFailures": self.tool_failures,
            "steerMessages": self.steer_messages,
            "inputTokens": self.input_tokens,
            "outputTokens": self.output_tokens,
            "totalTokens": self.total_tokens,
            "cachedInputTokens": self.cached_input_tokens,
            "cacheWriteInputTokens": self.cache_write_input_tokens,
            "cacheReported": self.cache_reported,
            "cacheHitRatio": self.cache_hit_ratio(),
            "tokensReported": self.tokens_reported(),
            "events": self.events,
            "droppedEvents": self.dropped_events,
            "toolCounts": counts,
            "countedLocally": local,
        })
    }
}

/// One task's statistics as reported to the user.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TaskStatsReport {
    pub(crate) task_id: String,
    /// The task's status word (`running|done|failed|cancelled|unknown`).
    pub(crate) status: String,
    pub(crate) is_done: bool,
    pub(crate) elapsed_ms: Option<u64>,
    pub(crate) stats: RunStats,
    /// True when [Self::stats] was counted by this session instead of served by
    /// the backend.
    pub(crate) local: bool,
    /// Cumulative file mutations of the run (a gauge; `None` when the engine never
    /// reported one — a browsing task does not track file mutations).
    ///
    /// Shown next to the tool-call count because that pair is the run's convergence
    /// signal: hundreds of tool calls with zero mutations is a run that will not
    /// reach the goal (issue #652).
    pub(crate) mutations: Option<u64>,
    /// Consecutive coding rounds that ran tools without changing a file (gauge).
    pub(crate) read_only_rounds: Option<u64>,
}

/// Parse a `GET /api/commands/{id}/stats` body.
///
/// Everything is optional for the same reason as [parse_events_page]: a report
/// must not die on a field the backend stopped sending. A body with no `stats`
/// object at all is an error (there is nothing to report), which the caller
/// surfaces as "could not read stats".
pub(crate) fn parse_task_stats(body: &str) -> Result<TaskStatsReport, String> {
    let value: Value = serde_json::from_str(body)
        .map_err(|e| format!("could not parse the stats response as JSON: {e}"))?;
    let stats = value
        .get("stats")
        .filter(|stats| stats.is_object())
        .ok_or_else(|| "the stats response carries no counters".to_string())?;

    let tool_counts = stats
        .get("toolCounts")
        .and_then(|v| v.as_object())
        .map(|counts| {
            counts
                .iter()
                .map(|(tool, count)| (tool.clone(), count.as_u64().unwrap_or(0)))
                .collect()
        })
        .unwrap_or_default();

    Ok(TaskStatsReport {
        task_id: string_field(&value, "taskId").unwrap_or_default(),
        status: string_field(&value, "status").unwrap_or_else(|| "unknown".to_string()),
        is_done: value.get("isDone").and_then(|v| v.as_bool()).unwrap_or(false),
        elapsed_ms: value.get("elapsedMs").and_then(|v| v.as_u64()),
        stats: RunStats {
            rounds: u64_field(stats, "rounds"),
            model_requests: u64_field(stats, "modelRequests"),
            tool_calls: u64_field(stats, "toolCalls"),
            tool_failures: u64_field(stats, "toolFailures"),
            steer_messages: u64_field(stats, "steerMessages"),
            input_tokens: u64_field(stats, "inputTokens"),
            output_tokens: u64_field(stats, "outputTokens"),
            total_tokens: u64_field(stats, "totalTokens"),
            cached_input_tokens: u64_field(stats, "cachedInputTokens"),
            cache_write_input_tokens: u64_field(stats, "cacheWriteInputTokens"),
            // An older backend sends neither the flag nor the counters: "unknown"
            // is the honest default, and a positive counter still proves a report.
            cache_reported: stats
                .get("cacheReported")
                .and_then(|v| v.as_bool())
                .unwrap_or_else(|| {
                    u64_field(stats, "cachedInputTokens") > 0
                        || u64_field(stats, "cacheWriteInputTokens") > 0
                }),
            events: u64_field(stats, "events"),
            dropped_events: u64_field(stats, "droppedEvents"),
            tool_counts,
        },
        local: false,
        // Absent means "not tracked" (a browsing task), which is not 0 files changed.
        mutations: stats.get("mutations").and_then(|v| v.as_u64()),
        read_only_rounds: stats.get("readOnlyRounds").and_then(|v| v.as_u64()),
    })
}

fn u64_field(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(|v| v.as_u64()).unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

/// Turns step events into the lines `agent run --follow` prints.
///
/// Colors are only emitted on a terminal: piped output (tests, CI, `| grep`)
/// stays byte-identical to the plain form.
struct Renderer {
    started: Instant,
    color: bool,
    quiet: bool,
    /// Columns a prose line may occupy — `COLUMNS`, clamped like the result
    /// renderer (40–400, default 100). Not a terminal probe: the same width in a
    /// pipe, in CI and in a test (format plan P1-2).
    width: usize,
    tool_index: u64,
    /// Calls whose result has not arrived yet: `(tool name, line index)`.
    ///
    /// A result line must name the same `#n` as its call, and a fast success
    /// prints no line at all — so the queue is drained for **every** result,
    /// rendered or not, or the numbering drifts (format plan P0-2).
    pending_calls: Vec<(String, u64)>,
    /// Successful model requests seen (`run.usage` steps), for the usage cadence.
    usage_requests: u64,
    /// Run-level prompt tokens seen so far (`run.usage` steps), for the cache-hit
    /// ratio: a per-request ratio would jump around and hide the run's trend.
    usage_input_tokens: u64,
    /// Run-level prompt tokens served from the provider cache, when reported.
    usage_cached_tokens: u64,
    /// Whether any usage step reported cache details (unknown ≠ 0%).
    usage_cache_reported: bool,
    /// When the last usage line was printed (time-based cadence).
    last_usage_at: Option<Instant>,
    /// Whether the one-shot 80% warning has been printed.
    warned_80: bool,
    /// Whether the budget-exhausted line has been printed.
    exhausted_printed: bool,
    /// Also print the events that are quiet by default — round markers and fast
    /// successful tools. `/verbose on` in the session; off otherwise (format plan
    /// P2-2).
    verbose: bool,
    /// Print the purpose line the model states with each tool call
    /// (`model.intent` steps). `/intent off` hides it; on by default because it is
    /// the one line that says WHY a tool is about to run.
    show_intent: bool,
    /// Print the tool lines themselves (`tool.call` / `tool.result`). `/tools off`
    /// silences them; the call numbering still advances so a re-enabled view is
    /// consistent.
    show_tool_calls: bool,
    /// The `questionId` of the `system.askUser` question the run is waiting on.
    ///
    /// The status envelope carries it too, but the live view learns about it from the
    /// `question.asked` step — keeping it here is what lets the prompt and `/answer`
    /// agree on which question is current without an extra status poll.
    pending_question: Option<String>,
}

/// How many model requests between two progress usage lines.
const USAGE_REQUESTS_PER_LINE: u64 = 10;

/// Minimum wall-clock spacing of progress usage lines.
const USAGE_LINE_INTERVAL: Duration = Duration::from_secs(15);

impl Renderer {
    fn new(started: Instant, color: bool, quiet: bool) -> Self {
        Self {
            started,
            color,
            quiet,
            width: crate::agent_result::width_from_columns(
                std::env::var("COLUMNS").ok().as_deref(),
            ),
            tool_index: 0,
            pending_calls: Vec::new(),
            usage_requests: 0,
            usage_input_tokens: 0,
            usage_cached_tokens: 0,
            usage_cache_reported: false,
            last_usage_at: None,
            warned_80: false,
            exhausted_printed: false,
            verbose: false,
            show_intent: true,
            show_tool_calls: true,
            pending_question: None,
        }
    }

    /// The question id the run is waiting on, when the live stream has seen one.
    fn pending_question(&self) -> Option<&str> {
        self.pending_question.as_deref()
    }

    fn elapsed(&self) -> String {
        format_elapsed(self.started.elapsed())
    }

    /// Render one event, if it is worth a line.
    fn render(&mut self, event: &TaskEvent) {
        if let Some(line) = self.format(event) {
            self.print(&line);
        }
    }

    /// The human-readable line for [event], or `None` for events that would
    /// only add noise (`round.start`, successful fast tools, terminal events —
    /// the follower prints its own completion line).
    fn format(&mut self, event: &TaskEvent) -> Option<String> {
        match event.kind.as_str() {
            "task.started" => {
                let text = event.text.as_deref().unwrap_or("task started");
                Some(format!("{} ▶ {}", self.time_prefix(), truncate(text, 120)))
            }
            "round.start" => {
                // Quiet by default: a long run has hundreds of rounds, and the
                // tool lines already show the work. `/verbose on` asks for them
                // (format plan P2-2).
                if !self.verbose {
                    return None;
                }
                let round = event
                    .turn
                    .map(|turn| format!("round {turn}"))
                    .unwrap_or_else(|| "round".to_string());
                Some(format!("{}   · {round}", self.time_prefix()))
            }
            "tool.call" => {
                self.tool_index += 1;
                let tool = event.tool.as_deref().unwrap_or("tool");
                let index = self.tool_index;
                // Keep the call until its result arrives: the result line names
                // the same `#n`, which is the only way to tell two calls of the
                // same tool apart.
                self.pending_calls.push((tool.to_string(), index));
                // `/tools off` hides the tool lines but must not disturb the
                // bookkeeping above: the queue is drained by the result, and the
                // numbering has to stay aligned with a view that turns them back on.
                if !self.show_tool_calls {
                    return None;
                }
                let args = event
                    .arguments
                    .as_deref()
                    .map(format_tool_arguments)
                    .unwrap_or_default();
                Some(format!(
                    "{} {} {}{}",
                    self.time_prefix(),
                    self.paint(&format!("#{index}"), Style::Dim),
                    self.paint(tool, Style::Tool),
                    args
                ))
            }
            "tool.result" => {
                let tool = event.tool.as_deref().unwrap_or("tool");
                // Drains even when the line below is skipped: a fast success
                // renders nothing, but it still frees its call.
                let call = self.take_pending_call(tool);
                if !self.show_tool_calls {
                    return None;
                }
                let failed = event.ok == Some(false);
                let slow = event.duration_ms.unwrap_or(0) >= SLOW_TOOL_MS;
                // `/verbose` also shows the fast successes — the ones that are
                // normally silent because a line each would bury the steps.
                if !failed && !slow && !self.verbose {
                    return None;
                }
                let duration = event
                    .duration_ms
                    .map(format_duration_ms)
                    .unwrap_or_else(|| "?".to_string());
                let call = match call {
                    Some(index) => format!("{} ", self.paint(&format!("#{index}"), Style::Dim)),
                    None => String::new(),
                };
                if failed {
                    let detail = event
                        .text
                        .as_deref()
                        .map(|text| truncate(text, RESULT_PREVIEW))
                        .unwrap_or_default();
                    Some(format!(
                        "{}   ↳ {}{} failed after {}: {}",
                        self.time_prefix(),
                        call,
                        tool,
                        duration,
                        self.paint(&detail, Style::Error)
                    ))
                } else {
                    Some(format!(
                        "{}   ↳ {}{} ok in {}",
                        self.time_prefix(),
                        call,
                        tool,
                        duration
                    ))
                }
            }
            "model.intent" => {
                let text = event.text.as_deref().unwrap_or_default();
                if text.is_empty() || !self.show_intent {
                    return None;
                }
                // `»` marks "the model's stated purpose for the next step". Wrapped
                // like the model's own text: one step's intent is a sentence, not a
                // single short line.
                let gutter = format!("{}   » ", self.time_prefix());
                Some(
                    wrap_with_gutter(&truncate(text, MODEL_TEXT_PREVIEW), &gutter, self.width)
                        .join("\n"),
                )
            }
            "model.text" => {
                let text = event.text.as_deref().unwrap_or_default();
                if text.is_empty() {
                    return None;
                }
                // `⋯` rather than `💭`: the emoji is a tofu box on conhost and in
                // any terminal without a colour-emoji font, and its width is not 1
                // (format plan P1-1).
                let gutter = format!("{}   ⋯ ", self.time_prefix());
                Some(
                    wrap_with_gutter(&truncate(text, MODEL_TEXT_PREVIEW), &gutter, self.width)
                        .join("\n"),
                )
            }
            "steer" => {
                let text = event.text.as_deref().unwrap_or_default();
                let gutter = format!("{}   ↪ steering delivered: ", self.time_prefix());
                Some(
                    wrap_with_gutter(&truncate(text, MODEL_TEXT_PREVIEW), &gutter, self.width)
                        .join("\n"),
                )
            }
            "steering.undelivered" => {
                // The backend drains whatever was typed after the last model round:
                // it can never be injected, but it is kept as a session correction for
                // the next task. The prompt already answered "steering queued", so
                // saying nothing here would report success for an unread instruction.
                let text = event.text.as_deref().unwrap_or_default();
                let gutter = format!(
                    "{}   ⚠ steering not delivered — the task ended first: ",
                    self.time_prefix()
                );
                Some(
                    wrap_with_gutter(&truncate(text, MODEL_TEXT_PREVIEW), &gutter, self.width)
                        .join("\n"),
                )
            }
            "follow_up" => {
                // Delivered at the stop point: the task did not end, it continues with
                // this message in the same conversation.
                let text = event.text.as_deref().unwrap_or_default();
                let gutter = format!("{}   ↪ follow-up delivered: ", self.time_prefix());
                Some(
                    wrap_with_gutter(&truncate(text, MODEL_TEXT_PREVIEW), &gutter, self.width)
                        .join("\n"),
                )
            }
            "follow_up.undelivered" => {
                let text = event.text.as_deref().unwrap_or_default();
                let gutter = format!(
                    "{}   ⚠ follow-up not delivered — the task ended first: ",
                    self.time_prefix()
                );
                Some(
                    wrap_with_gutter(&truncate(text, MODEL_TEXT_PREVIEW), &gutter, self.width)
                        .join("\n"),
                )
            }
            "run.usage" => self.format_usage(event),
            // Decision steps (issue #652): the engine's own verdicts were log-only
            // before, so a human watching `--follow` saw the tool lines but not why
            // the run was about to be judged failed. Three lines, not one per gate:
            // a pass stays silent (the completion line reports success), a rejection
            // is the thing worth interrupting the scroll for.
            "gate.evaluated" => {
                let detail = event.detail.as_ref()?;
                if detail.get("passed").and_then(|v| v.as_bool()) != Some(false) {
                    return None;
                }
                let violations = detail
                    .get("violations")
                    .and_then(|v| v.as_array())
                    .map(Vec::len)
                    .unwrap_or(0);
                let first = detail
                    .get("violations")
                    .and_then(|v| v.as_array())
                    .and_then(|items| items.first())
                    .and_then(|v| v.as_str())
                    .unwrap_or("the completion report did not hold");
                Some(format!(
                    "{}   ⏱ gate rejected: {} violation(s) — {}",
                    self.time_prefix(),
                    violations,
                    truncate(first, 160)
                ))
            }
            "repair.round" => {
                let detail = event.detail.as_ref()?;
                let round = detail.get("round").and_then(|v| v.as_i64()).unwrap_or(0);
                let max = detail.get("maxRounds").and_then(|v| v.as_i64()).unwrap_or(0);
                let reason = detail
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .unwrap_or("verification did not pass");
                Some(format!(
                    "{}   🔁 repair round {round}/{max} — {}",
                    self.time_prefix(),
                    truncate(reason, 160)
                ))
            }
            "finish.amend" => {
                let added = event
                    .detail
                    .as_ref()
                    .and_then(|detail| detail.get("added"))
                    .and_then(|v| v.as_array())
                    .map(Vec::len)
                    .unwrap_or(0);
                Some(format!(
                    "{}   ✔ finish report amended from the mutation trace: +{added} file(s)",
                    self.time_prefix()
                ))
            }
            // Permission queue (issue #652, P1-6): a run parked on an approval looks exactly
            // like a slow tool, so the live view says it is WAITING — and says what the
            // operator's answer was, instead of only changing on the next poll of
            // `GET /api/agent/{taskId}/access`.
            "access.requested" => {
                let detail = event.detail.as_ref()?;
                let target = detail
                    .get("target")
                    .and_then(|v| v.as_str())
                    .unwrap_or("(unknown)");
                let effect = detail
                    .get("effect")
                    .and_then(|v| v.as_str())
                    .unwrap_or("access");
                let request_id = detail
                    .get("requestId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("?");
                Some(format!(
                    "{}   ⏸ waiting for approval: {effect} {target} ({request_id}) — \
                     /approve {request_id} in `agent run -i`, or POST /api/agent/{{taskId}}/access/{request_id}/approve",
                    self.time_prefix()
                ))
            }
            "access.resolved" => {
                let detail = event.detail.as_ref()?;
                let decision = detail
                    .get("decision")
                    .and_then(|v| v.as_str())
                    .unwrap_or("decided");
                let request_id = detail
                    .get("requestId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("?");
                let reason = detail
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .filter(|reason| !reason.is_empty());
                let icon = if decision == "approved" { "✔" } else { "✖" };
                let tail = reason.map(|r| format!(" — {}", truncate(r, 140))).unwrap_or_default();
                Some(format!(
                    "{}   {icon} access {decision}: {request_id}{tail}",
                    self.time_prefix()
                ))
            }
            // Which browser this task drives, and why: `b4.selectChannel` opens the gate the
            // browser commands below depend on, so the live view shows the decision next to
            // them instead of leaving it in the backend log.
            "browser.channel.selected" => {
                let detail = event.detail.as_ref()?;
                let action = detail
                    .get("action")
                    .and_then(|v| v.as_str())
                    .unwrap_or("channel");
                let target = detail
                    .get("target")
                    .and_then(|v| v.as_str())
                    .filter(|target| !target.is_empty());
                let reason = detail
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .filter(|reason| !reason.is_empty());
                let bound = target.map(|t| format!(" {t}")).unwrap_or_default();
                let tail = reason.map(|r| format!(" — {}", truncate(r, 140))).unwrap_or_default();
                Some(format!(
                    "{}   🌐 browser channel: {action}{bound}{tail}",
                    self.time_prefix()
                ))
            }
            // `system.askUser` (query to the operator): a run waiting for an answer is
            // `running`, so without these steps a live viewer would read the wait as a slow
            // model. `question.asked` names the id `/answer` needs; the answered/expired
            // steps clear the prompt state so a second question starts clean.
            "question.asked" => {
                let detail = event.detail.as_ref()?;
                let question_id = detail
                    .get("questionId")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                let question = detail
                    .get("question")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                self.pending_question = Some(question_id.to_string());
                let options = detail
                    .get("options")
                    .and_then(|v| v.as_array())
                    .map(|options| {
                        options
                            .iter()
                            .filter_map(|option| option.as_str())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let choices = if options.is_empty() {
                    String::new()
                } else {
                    format!(" [options: {}]", options.join(" | "))
                };
                Some(format!(
                    "{}   ❓ waiting for an answer ({question_id}): {}{choices} — \
                     /answer <text> (a plain line still steers the task)",
                    self.time_prefix(),
                    truncate(question, 160)
                ))
            }
            "question.answered" => {
                let detail = event.detail.as_ref()?;
                let question_id = detail
                    .get("questionId")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                if self.pending_question.as_deref() == Some(question_id) {
                    self.pending_question = None;
                }
                let answer = detail
                    .get("answer")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                let source = detail
                    .get("source")
                    .and_then(|v| v.as_str())
                    .unwrap_or("operator");
                Some(format!(
                    "{}   ✔ answered ({question_id}, {source}): {}",
                    self.time_prefix(),
                    truncate(answer, 160)
                ))
            }
            "question.expired" => {
                let detail = event.detail.as_ref()?;
                let question_id = detail
                    .get("questionId")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                if self.pending_question.as_deref() == Some(question_id) {
                    self.pending_question = None;
                }
                let reason = detail
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .unwrap_or("expired");
                Some(format!(
                    "{}   ⌛ question not answered ({question_id}): {reason}",
                    self.time_prefix()
                ))
            }
            _ => None,
        }
    }

    /// Pair a result with the call it answers, and free that call.
    ///
    /// Matched by tool name first; a result that names no pending call takes the
    /// oldest one, because the CLI runs one tool per round so call order and
    /// result order agree. `None` when this session started following mid-run
    /// (a result whose call was never seen) — the line then carries no `#n`
    /// rather than a made-up one. Exact pairing needs the backend's `callId`
    /// (plan P2-1); this is the documented heuristic until then.
    fn take_pending_call(&mut self, tool: &str) -> Option<u64> {
        if self.pending_calls.is_empty() {
            return None;
        }
        let position = self
            .pending_calls
            .iter()
            .position(|(name, _)| name == tool)
            .unwrap_or(0);
        Some(self.pending_calls.remove(position).1)
    }

    /// The cost line: cumulative tokens against the run's effective budget.
    ///
    /// A 5M-token cap used to be discovered only in the abort: `--follow` showed no
    /// token information at all, so a 15-minute run looked healthy until it died
    /// (2026-10-28 baseline: 5,006,041 tokens, zero advance warning). The line is
    /// throttled (every [USAGE_REQUESTS_PER_LINE] requests or [USAGE_LINE_INTERVAL])
    /// so it stays readable, but the 80% warning and the exhaustion line always print.
    fn format_usage(&mut self, event: &TaskEvent) -> Option<String> {
        self.usage_requests += 1;
        // Accumulate the run-level prompt/cache counters before any early return:
        // the cadence check below intentionally skips lines, and skipped steps
        // must still count toward the run's hit ratio.
        if let Some(input) = event.input_tokens {
            self.usage_input_tokens += input;
        }
        if let Some(cached) = event.cached_input_tokens {
            self.usage_cached_tokens += cached;
            self.usage_cache_reported = true;
        }
        if event.cache_write_input_tokens.is_some() {
            self.usage_cache_reported = true;
        }
        let cumulative = event.cumulative_tokens?;
        let budget = event.budget_tokens.unwrap_or(0);
        let now = Instant::now();
        let fraction = if budget > 0 {
            cumulative as f64 / budget as f64
        } else {
            0.0
        };

        if budget > 0 && fraction >= 1.0 && !self.exhausted_printed {
            self.exhausted_printed = true;
            return Some(format!(
                "{} {} cache-miss token budget exhausted: {} / {} — the run is being aborted",
                self.time_prefix(),
                self.paint("✖", Style::Error),
                format_token_amount(cumulative),
                format_token_amount(budget),
            ));
        }

        let warn_now = budget > 0 && fraction >= 0.8 && !self.warned_80;
        let due_by_requests = self.usage_requests % USAGE_REQUESTS_PER_LINE == 0;
        let due_by_time = self
            .last_usage_at
            .map(|at| now.duration_since(at) >= USAGE_LINE_INTERVAL)
            .unwrap_or(true);
        if !(warn_now || due_by_requests || due_by_time) {
            return None;
        }
        self.last_usage_at = Some(now);

        let ratio = if budget > 0 {
            format!(" / {} ({:.0}%)", format_token_amount(budget), fraction * 100.0)
        } else {
            String::new()
        };
        let mut line = format!(
            "{} budget {}{}{} · {} requests",
            self.time_prefix(),
            format_token_amount(cumulative),
            ratio,
            self.format_usage_cache(),
            self.usage_requests
        );
        if warn_now {
            self.warned_80 = true;
            line = format!(
                "{} {} 80% of the cache-miss budget used",
                line,
                self.paint("⚠", Style::Error)
            );
        }
        Some(line)
    }

    /// ` · cache 18.0k (75%)` for the run so far, or `""` when the provider
    /// reported no cache details — an unknown cache must not read as 0%.
    fn format_usage_cache(&self) -> String {
        if !self.usage_cache_reported || self.usage_input_tokens == 0 {
            return String::new();
        }
        let ratio = self.usage_cached_tokens as f64 / self.usage_input_tokens as f64;
        format!(
            " · cache {} ({:.0}%)",
            format_token_amount(self.usage_cached_tokens),
            ratio * 100.0
        )
    }

    /// Print a human-readable line.
    ///
    /// Suppressed under `--quiet` and under the global `--json`: that flag
    /// promises exactly one JSON envelope on stdout, so a live step line would
    /// corrupt it (the same reason `cli_println!` is silent there).
    fn print(&self, line: &str) {
        if !human_output_enabled(self.quiet) {
            return;
        }
        crate::print_stdout_line(line);
    }

    fn time_prefix(&self) -> String {
        self.paint(&format!("[{}]", self.elapsed()), Style::Dim)
    }

    fn paint(&self, text: &str, style: Style) -> String {
        if !self.color {
            return text.to_string();
        }
        format!("\x1b[{}m{}\x1b[0m", style.code(), text)
    }
}

#[derive(Clone, Copy)]
enum Style {
    Dim,
    Tool,
    Error,
}

impl Style {
    fn code(self) -> &'static str {
        match self {
            Style::Dim => "2",
            Style::Tool => "36",
            Style::Error => "31",
        }
    }
}

fn format_elapsed(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

/// True when human-readable lines may be written to stdout.
fn human_output_enabled(quiet: bool) -> bool {
    !quiet && !crate::json_active()
}

/// Whether this session may draw — and therefore own — the prompt line.
///
/// Both ends have to be terminals. `-i | tee log` has a TTY stdin and a pipe for
/// stdout: taking the terminal there wrote the prompt and its `\r\x1b[J` redraw
/// into the log, so the file was neither readable nor machine-parseable. With
/// `--quiet` / `--json` stdout belongs to the machine, and a session fed by a
/// pipe has no prompt line to draw at all.
fn prompt_owner(stdin_is_tty: bool, stdout_is_tty: bool, human_output: bool) -> bool {
    stdin_is_tty && stdout_is_tty && human_output
}

/// True when a follower may print an out-of-band notice (retry, fallback).
///
/// NDJSON is machine output end to end: a prose line would make the stream
/// unparseable, so notices are dropped there — the eventual failure still
/// reaches the terminal through the non-zero exit and stderr.
fn notice_enabled(ndjson: bool, quiet: bool) -> bool {
    !ndjson && human_output_enabled(quiet)
}

fn format_duration_ms(duration_ms: i64) -> String {
    if duration_ms >= 1_000 {
        format!("{:.1}s", duration_ms as f64 / 1000.0)
    } else {
        format!("{duration_ms}ms")
    }
}

/// A run's duration: `18.4s` under a minute, `3m12s` under an hour, `1h04m`
/// above — a coding run can last hours, and `7200.0s` is unreadable.
pub(crate) fn format_run_duration(duration_ms: u64) -> String {
    if duration_ms < 60_000 {
        return format!("{:.1}s", duration_ms as f64 / 1000.0);
    }
    let secs = duration_ms / 1_000;
    if secs < 3_600 {
        return format!("{}m{:02}s", secs / 60, secs % 60);
    }
    let minutes = (secs / 60) % 60;
    format!("{}h{:02}m", secs / 3_600, minutes)
}

/// Group digits (`48231` → `48,231`) so a token total is readable at a glance.
pub(crate) fn format_thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// A token amount in the shortest readable form: `48231` → `48.2k`, `1240000` → `1.24M`.
///
/// A usage line has to fit next to the elapsed time; the exact digit string is
/// what `agent result --json` / `/stats` are for.
pub(crate) fn format_token_amount(value: u64) -> String {
    if value >= 1_000_000 {
        format!("{:.2}M", value as f64 / 1_000_000.0)
    } else if value >= 10_000 {
        format!("{:.1}k", value as f64 / 1_000.0)
    } else {
        format_thousands(value)
    }
}

/// The budget a terminal line gives the `stats` endpoint.
///
/// The counters are a convenience: the line must appear at once even when the
/// backend is slow about them.
const TERMINAL_STATS_BUDGET: Duration = Duration::from_secs(2);

/// How a task ended — the verdict word of its terminal line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TerminalStatus {
    Completed,
    Failed,
    Cancelled,
}

/// Whether the current silence warrants a liveness line.
///
/// Two time-based knobs, so a 400 ms tick can ask freely: the run must have been
/// silent for [HEARTBEAT_SILENCE], and two lines never come closer than
/// [HEARTBEAT_INTERVAL].
fn heartbeat_due(silent_for: Duration, since_last_heartbeat: Option<Duration>) -> bool {
    if silent_for < HEARTBEAT_SILENCE {
        return false;
    }
    since_last_heartbeat.map_or(true, |since| since >= HEARTBEAT_INTERVAL)
}

/// `[02:39]   ⋯ still running · 5 step(s) · 30s since the last step`.
fn heartbeat_line(time_prefix: &str, steps: u64, silent_for: Duration) -> String {
    format!(
        "{time_prefix}   ⋯ still running · {steps} step(s) · {} since the last step",
        format_silence(silent_for)
    )
}

/// A silence duration short enough to read at a glance: `30s`, then `2m35s`.
fn format_silence(duration: Duration) -> String {
    let secs = duration.as_secs();
    if secs < 60 {
        format!("{secs}s")
    } else {
        format_run_duration(duration.as_millis() as u64)
    }
}

/// The one line every mode ends a task with.
///
/// The same event used to be worded three ways: `-i` printed
/// `✔ done in 18.4s · <id>` (time and id, but no verdict word), `--follow`
/// printed `✔ Agent completed in 18.4s` (no id), and `--wait` printed
/// `Agent completed in 18.4s:` (neither mark nor id). A log line could not say
/// which mode produced it or which task it belonged to.
///
/// `suffix` is the run's cost chain (`3 round(s) · 39 tool(s) · 54.4k tokens`)
/// for a completed task, the tool count for a cancelled one, and unused for a
/// failure; `reason` is the backend's failure reason.
pub(crate) fn terminal_status_line(
    status: TerminalStatus,
    elapsed: Duration,
    task_id: &str,
    suffix: &str,
    reason: Option<&str>,
) -> String {
    let duration = format_run_duration(elapsed.as_millis() as u64);
    let mut line = match status {
        TerminalStatus::Completed => format!("✔ Agent completed in {duration} · {task_id}"),
        TerminalStatus::Failed => format!("✖ failed · {task_id} · {duration}"),
        TerminalStatus::Cancelled => format!("⏹ cancelled · {task_id} · {duration}"),
    };
    if !suffix.is_empty() {
        line.push_str(" · ");
        line.push_str(suffix);
    }
    if let Some(reason) = reason.map(str::trim).filter(|reason| !reason.is_empty()) {
        line.push_str(" — ");
        line.push_str(reason);
    }
    line
}

/// `access_denied: editing /etc/hosts is refused` — the tail of a failure line.
///
/// The machine code is what makes a failure actionable (`TOKEN_BUDGET` and
/// `ACCESS_DENIED` want different next steps), so it leads; it is lowercased for
/// the human line the same way `agent result`'s verdict does.
fn failure_detail(progress: Option<&StatusProgress>) -> Option<String> {
    let reason = progress
        .and_then(|progress| progress.message.as_deref())
        .map(str::trim)
        .filter(|reason| !reason.is_empty());
    let code = progress
        .and_then(|progress| progress.error_code.as_deref())
        .map(str::trim)
        .filter(|code| !code.is_empty())
        .map(str::to_lowercase);
    match (code.as_deref(), reason) {
        (Some(code), Some(reason)) => Some(format!("{code}: {reason}")),
        (Some(code), None) => Some(code.to_string()),
        (None, Some(reason)) => Some(reason.to_string()),
        (None, None) => None,
    }
}

/// The machine-readable failure code of an exhausted (cache-miss) token budget.
const ERROR_TOKEN_BUDGET: &str = "TOKEN_BUDGET";

/// `    resume: agent run --resume <id> · /status for the envelope`, or `None`
/// when the backend does not say the task can be continued.
///
/// A budget abort adds the doubled `--token-budget`, because resuming the same
/// task under the same exhausted cap would abort again immediately: the point of
/// the hint is the command that actually continues the work.
fn resume_hint_line(task_id: &str, progress: Option<&StatusProgress>) -> Option<String> {
    if !progress.and_then(|progress| progress.resumable).unwrap_or(false) {
        return None;
    }
    let budget_abort = progress
        .and_then(|progress| progress.error_code.as_deref())
        .is_some_and(|code| code == ERROR_TOKEN_BUDGET);
    let budget = if budget_abort {
        budget_abort_continue(progress)
            .map(|budget| format!(" --token-budget {budget}"))
            .unwrap_or_default()
    } else {
        String::new()
    };
    Some(format!(
        "    resume: agent run --resume {task_id}{budget} · /status for the envelope"
    ))
}

/// The budget to request when continuing after a budget abort: double the cap the
/// run enforced, or `None` when that cap is unknown/unlimited.
fn budget_abort_continue(progress: Option<&StatusProgress>) -> Option<u64> {
    continued_budget(progress?.effective_budget)
}

/// Double an exhausted budget so one "continue" buys another full window.
///
/// `None` (unknown budget) and `0` (unlimited) have nothing to double; the
/// continue command then simply omits `--token-budget`.
fn continued_budget(budget: Option<u64>) -> Option<u64> {
    budget.filter(|budget| *budget > 0).map(|budget| budget.saturating_mul(2))
}

/// One suggested follow-up, offered as a numbered choice after a task ends.
///
/// The `command` is what selecting it runs: either a REPL command (`/resume
/// --budget N` — the one "continue" that is not a new task) or the **task text**
/// of a predicted follow-up, which goes through exactly the path a typed task
/// takes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NextAction {
    /// Short intent shown to the user ("review the 2 changed file(s)").
    label: String,
    /// What selecting it runs.
    command: String,
}

/// What the interactive session knows about a finished task when it decides what
/// to offer next.
///
/// The follow-ups are built from what the run actually produced — the files it
/// changed, the problems it left open, and the next steps the model proposed in
/// its own completion report — not from the CLI's command list. That is the whole
/// difference between "here are three commands you could type" (which the user
/// already had to know) and "here is what you probably want to do next".
#[derive(Debug, Clone, Default)]
struct TaskOutcome {
    /// `done`, `failed`, `cancelled` (the terminal status word).
    status: String,
    /// Machine failure code (`TOKEN_BUDGET`, `NOOP_LIMIT`, …).
    error_code: Option<String>,
    /// Whether `agent run --resume <id>` can continue it.
    resumable: bool,
    /// The cache-miss budget the run enforced (`None` = unknown, `0` = unlimited).
    budget: Option<u64>,
    /// The task text the user typed.
    task: Option<String>,
    /// Whether this task ran as a coding task.
    coding: bool,
    /// The payload facts (files, findings, problems, the model's suggestions).
    digest: crate::agent_result::ResultDigest,
}

impl TaskOutcome {
    fn can_continue(&self) -> bool {
        self.resumable || self.error_code.as_deref() == Some(ERROR_TOKEN_BUDGET)
    }

    /// The failure line's reason, for a "diagnose it" follow-up.
    fn reason(&self) -> Option<&str> {
        self.digest
            .summary
            .as_deref()
            .map(str::trim)
            .filter(|reason| !reason.is_empty())
    }
}

/// How many follow-ups the block offers.
const NEXT_ACTIONS: usize = 3;

/// Upper bound on a rendered follow-up label.
const NEXT_LABEL_MAX: usize = 72;

/// The follow-ups worth offering after a task ends: **tasks the user is likely to
/// want next**, in priority order.
///
/// Three sources, most-predictive first:
/// 1. the model's own `nextSuggestions` from its completion report (it just did the
///    work, so it knows what is left);
/// 2. an open `problems` entry — the most actionable thing a run can leave behind;
/// 3. deterministic intents derived from the outcome: review the diff, run the
///    tests, commit, dig into a finding, diagnose a failure.
///
/// The list never falls back to `/stats` / `/new`: the user can type either, and a
/// menu slot spent on the CLI's own bookkeeping is a slot not spent on the work.
fn next_actions(outcome: &TaskOutcome) -> Vec<NextAction> {
    let mut actions: Vec<NextAction> = Vec::new();

    // The one action that is not a new task: continuing an interrupted run is what
    // a resumable failure (a budget abort, a cancel) is FOR.
    if outcome.can_continue() {
        let budget = continued_budget(outcome.budget);
        let label = match budget {
            Some(budget) => format!(
                "continue with a {} cache-miss budget",
                format_token_amount(budget)
            ),
            None => "continue this task".to_string(),
        };
        let command = match budget {
            Some(budget) => format!("/resume --budget {budget}"),
            None => "/resume".to_string(),
        };
        actions.push(NextAction { label, command });
    }

    for (label, task) in predicted_tasks(outcome) {
        if actions.len() >= NEXT_ACTIONS {
            break;
        }
        push_task(&mut actions, &label, &task);
    }

    actions
}

/// Add a task-shaped follow-up unless it duplicates one already offered.
///
/// Deduplication is on the task text, not the label: the model's suggestions and
/// the deterministic ones routinely say the same thing in different words ("run
/// the tests" vs "run the tests for browser4-rest"), and two menu entries that
/// start the same task are worse than one.
fn push_task(actions: &mut Vec<NextAction>, label: &str, task: &str) {
    let task = task.trim();
    let label = one_line(label);
    if task.is_empty() || label.is_empty() {
        return;
    }
    let normalized = |text: &str| one_line(text).to_lowercase();
    let candidate = normalized(task);
    if actions
        .iter()
        .any(|action| normalized(&action.command) == candidate)
    {
        return;
    }
    actions.push(NextAction {
        label: truncate(&label, NEXT_LABEL_MAX),
        command: task.to_string(),
    });
}

/// The task-shaped follow-ups of [outcome], most useful first.
fn predicted_tasks(outcome: &TaskOutcome) -> Vec<(String, String)> {
    let mut tasks: Vec<(String, String)> = Vec::new();
    let files = &outcome.digest.files;
    let findings = &outcome.digest.findings;
    let problems = &outcome.digest.problems;
    let listing = summary_of(files, 6);

    // The model's own proposal is the best predictor there is: it just did the
    // work and its completion report says what it could not finish.
    for suggestion in &outcome.digest.next_suggestions {
        let suggestion = one_line(suggestion);
        if suggestion.is_empty() {
            continue;
        }
        tasks.push((suggestion.clone(), suggestion));
    }

    if let Some(problem) = problems.first() {
        let problem = one_line(problem);
        tasks.push((
            format!("fix what it left open: {problem}"),
            format!("Fix the problem the previous task left open: {problem}"),
        ));
    }

    if outcome.status == "failed" {
        let reason = outcome
            .reason()
            .map(one_line)
            .unwrap_or_else(|| "the run failed without a recorded reason".to_string());
        tasks.push((
            "find out why it failed".to_string(),
            format!(
                "Investigate why the previous task failed and report the root cause with \
                 evidence: {reason}"
            ),
        ));
        // A failure that cannot be resumed is still worth another attempt: the common
        // causes (a flaky browser, a provider hiccup) are not the instruction's fault.
        if !outcome.can_continue() {
            if let Some(task) = outcome.task.as_deref().map(one_line).filter(|t| !t.is_empty()) {
                tasks.push(("try the same task again".to_string(), task));
            }
        }
    }

    if outcome.coding {
        if !files.is_empty() {
            tasks.push((
                format!("review the {} changed file(s)", files.len()),
                format!(
                    "Review the changes the previous task made ({listing}) and flag risky, \
                     incomplete or inconsistent edits."
                ),
            ));
            if let Some(module) = files.first().and_then(|file| module_of(file)) {
                tasks.push((
                    format!("run the {module} tests"),
                    format!("Run the tests covering {module} and fix anything that fails."),
                ));
            }
            tasks.push((
                "commit the change".to_string(),
                format!(
                    "Commit the changes from the previous task ({listing}) with a descriptive \
                     message."
                ),
            ));
        } else {
            tasks.push((
                "check the build and tests".to_string(),
                "Run the project build and its tests, and report exactly what fails.".to_string(),
            ));
            tasks.push((
                "add tests for the change".to_string(),
                "Add tests covering the change the previous task made, then run them.".to_string(),
            ));
        }
    } else if let Some(finding) = findings.first() {
        let finding = one_line(finding);
        tasks.push((
            format!("dig into: {finding}"),
            format!(
                "Go deeper on this finding from the previous task and report the underlying \
                 details with sources: {finding}"
            ),
        ));
    }

    if outcome.status == "cancelled" && !files.is_empty() {
        tasks.push((
            format!("review what it produced ({} file(s))", files.len()),
            format!(
                "Review what the interrupted task already produced ({listing}) and say what is \
                 still missing."
            ),
        ));
    }

    // A browser run's deliverable is data, so the useful next step is turning the
    // conversation into a file (or confirming the other findings hold). A FAILED run
    // has no result to save — offering it there would point at nothing.
    if !outcome.coding && outcome.status != "failed" {
        tasks.push((
            "save the result to a file".to_string(),
            "Write the previous task's result to a Markdown file in the workspace, with the \
             sources it came from."
                .to_string(),
        ));
        if findings.len() > 1 {
            tasks.push((
                format!("check the other {} finding(s)", findings.len() - 1),
                format!(
                    "Verify the remaining findings of the previous task and report which ones no \
                     longer hold: {}",
                    summary_of(&findings[1..], 4)
                ),
            ));
        }
    }

    tasks
}

/// At most [max] entries, joined for a prompt line.
fn summary_of(items: &[String], max: usize) -> String {
    let shown: Vec<&str> = items.iter().take(max).map(String::as_str).collect();
    let mut text = shown.join(", ");
    if items.len() > max {
        text.push_str(&format!(", … ({} more)", items.len() - max));
    }
    text
}

/// The module a changed file belongs to: the segment before `/src/`
/// (`browser4-rest/src/main/...` → `browser4-rest`), else the first segment.
fn module_of(file: &str) -> Option<String> {
    let normalized = file.replace('\\', "/");
    let parts: Vec<&str> = normalized
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let candidate = match parts.iter().position(|part| *part == "src") {
        Some(index) if index > 0 => parts[index - 1],
        _ if parts.len() >= 2 => parts[0],
        _ => return None,
    };
    let looks_like_a_name = !candidate.is_empty()
        && !candidate.contains('.')
        && !candidate.contains(':')
        && candidate
            .chars()
            .all(|ch| ch.is_alphanumeric() || ch == '-' || ch == '_');
    looks_like_a_name.then(|| candidate.to_string())
}

/// One line, whitespace collapsed and length bounded — the shape every label and
/// task text in the block takes.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The numbered choice block: one header plus one line per predicted next step.
///
/// The block shows the **intent**, never the command behind it: `▸ 1) run the
/// browser4-rest tests` is what the user is choosing between, and the exact task
/// text appears as `▶ task <id> — …` when it starts.
fn format_next_actions(actions: &[NextAction]) -> Vec<String> {
    if actions.is_empty() {
        return Vec::new();
    }
    let mut lines = vec!["likely next steps (type a number, or your own task):".to_string()];
    for (index, action) in actions.iter().enumerate() {
        lines.push(format!("  {}) {}", index + 1, action.label));
    }
    lines
}

/// The action index a typed line selects, when it is a bare number in range.
///
/// Numbers are only a selection while a suggestion block is on screen; any other
/// input (a task, a `/command`) supersedes the block.
fn action_selection(line: &str, count: usize) -> Option<usize> {
    let selected: usize = line.trim().parse().ok()?;
    // `then` (not `then_some`): the subtraction must not run for "0".
    (1..=count).contains(&selected).then(|| selected - 1)
}

/// `/result [<task-id>] [--json] [--full]` → `(task id, raw, full)`.
///
/// A bare word is a task id: any task of this session can be re-read, so the
/// alternative is leaving the session for `agent result <id>`.
fn parse_result_args(argument: &str) -> Result<(Option<String>, bool, bool), String> {
    let mut raw = false;
    let mut full = crate::pretty_active();
    let mut named: Option<String> = None;
    for token in argument.split_whitespace() {
        match token {
            "--json" | "-j" => raw = true,
            "--full" | "-f" => full = true,
            other if other.starts_with('-') => {
                return Err(format!(
                    "usage: /result [<task-id>] [--json] [--full] (got '{other}')"
                ));
            }
            other => named = Some(other.to_string()),
        }
    }
    Ok((named, raw, full))
}

/// `/resume [--budget <tokens>] [task-id]` → `(task-id, budget)`.
///
/// Deliberately tiny: the command owns no state, and an unknown flag or a
/// non-numeric budget is reported instead of silently resuming under the old cap
/// (the exact failure mode `--token-budget` exists to prevent).
fn parse_resume_args(argument: &str) -> Result<(Option<String>, Option<i64>), String> {
    let mut task_id = None;
    let mut budget = None;
    let mut tokens = argument.split_whitespace();
    while let Some(token) = tokens.next() {
        match token {
            "--budget" => {
                let Some(raw) = tokens.next() else {
                    return Err(
                        "--budget expects a non-negative integer (0 = unlimited)".to_string(),
                    );
                };
                budget = Some(parse_budget_value(raw)?);
            }
            flag if flag.starts_with("--") => {
                return Err(format!(
                    "unknown option '{flag}' — usage: /resume [--budget <tokens>] [task-id]"
                ));
            }
            id => task_id = Some(id.to_string()),
        }
    }
    Ok((task_id, budget))
}

/// A `--budget` value: a non-negative integer, or `unlimited` (0).
fn parse_budget_value(raw: &str) -> Result<i64, String> {
    let text = raw.trim();
    if text.eq_ignore_ascii_case("unlimited") {
        return Ok(0);
    }
    match text.parse::<i64>() {
        Ok(value) if value >= 0 => Ok(value),
        _ => Err(format!(
            "--budget expects a non-negative integer (0 = unlimited), got '{raw}'"
        )),
    }
}

/// The `/status` line: `task <id> · <status> · N step(s) — <message>`.
///
/// The old line glued the message on with a space, so an absent message left a
/// trailing space and the task id had no label. Both made the line awkward to
/// read and to copy (format plan P1-9).
fn status_line(
    task_id: &str,
    progress: &StatusProgress,
    elapsed: Option<Duration>,
    last_step: Option<(&str, Duration)>,
) -> String {
    let mut line = format!("task {task_id} · {}", progress.word);
    if progress.tools > 0 {
        line.push_str(&format!(" · {} step(s)", progress.tools));
    }
    if let Some(elapsed) = elapsed {
        line.push_str(&format!(
            " · {}",
            format_run_duration(elapsed.as_millis() as u64)
        ));
    }
    // What it is doing beats what the backend calls it: "Agent is working" is the
    // same line for every run, while the last step names the actual work.
    if let Some((step, silent_for)) = last_step {
        line.push_str(&format!(
            " — {step} ({} ago)",
            format_silence(silent_for)
        ));
    } else if let Some(message) = progress
        .message
        .as_deref()
        .map(str::trim)
        .filter(|message| !message.is_empty())
    {
        line.push_str(&format!(" — {message}"));
    }
    line
}

/// The task text as the submit line shows it: one line, at most 60 characters.
///
/// A task pasted with newlines would otherwise turn `▶ task <id> — …` into a
/// multi-line block that breaks the one-task-one-header rhythm (format plan P1-6).
fn task_label(task: &str) -> String {
    let single = task.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate(&single, 60)
}

/// Parse the argument of a session toggle (`/coding`, `/quiet`, `/verbose`).
///
/// `Some(None)` is a bare command — "flip it"; `None` is unusable input, which the
/// caller answers with a usage line.
fn parse_toggle(argument: &str) -> Option<Option<bool>> {
    match argument.trim().to_lowercase().as_str() {
        "" => Some(None),
        "on" | "true" | "1" | "yes" => Some(Some(true)),
        "off" | "false" | "0" | "no" => Some(Some(false)),
        _ => None,
    }
}

/// The session commands: name, group, and a one-line description.
///
/// One table serves the grouped `/help`, `/help <command>` and Tab completion, so
/// a command cannot be added to one of them and forgotten in the others. Aliases
/// (`h`, `?`, `q`, `stop`, `exit`, `follow-up`) stay out: the canonical name is
/// what help and completion should teach.
const SESSION_HELP: &[(&str, &str, &str)] = &[
    (
        "status",
        "observe",
        "status of the running (or last) task: steps, elapsed time, last step",
    ),
    (
        "result",
        "observe",
        "re-print a finished result ([<task-id>] [--json] [--full])",
    ),
    (
        "stats",
        "observe",
        "run statistics: LLM rounds/requests, tokens, tool calls ([task-id])",
    ),
    (
        "events",
        "observe",
        "raw JSON of the last n steps (default 20)",
    ),
    (
        "access",
        "observe",
        "pending access requests and active grants ([task-id])",
    ),
    (
        "cancel",
        "task control",
        "cancel the running task (same as Ctrl+C)",
    ),
    (
        "resume",
        "task control",
        "continue an interrupted task ([--budget <n>] [task-id])",
    ),
    (
        "rewind",
        "task control",
        "continue the conversation from where a task began (<task-id> | off)",
    ),
    (
        "followup",
        "task control",
        "deliver <text> when the running task would finish (same task)",
    ),
    (
        "approve",
        "task control",
        "approve a pending access request ([request-id] [task-id])",
    ),
    (
        "deny",
        "task control",
        "deny a pending access request ([request-id] [task-id])",
    ),
    (
        "answer",
        "task control",
        "answer the question the run is waiting on (<text>)",
    ),
    (
        "help",
        "session",
        "this list; /help <command> describes one command",
    ),
    (
        "tasks",
        "session",
        "the tasks this session ran, newest first ([n])",
    ),
    (
        "new",
        "session",
        "start a new session (fresh agent context)",
    ),
    ("session", "session", "print the current session id"),
    (
        "coding",
        "session",
        "treat following tasks as coding tasks ([on|off])",
    ),
    (
        "add-dir",
        "session",
        "grant the following tasks an extra folder (<dir>)",
    ),
    (
        "dirs",
        "session",
        "list the granted folders, or drop them ([clear])",
    ),
    (
        "quiet",
        "session",
        "silence the session's human lines ([on|off])",
    ),
    (
        "verbose",
        "session",
        "also print round markers and fast successful tools ([on|off])",
    ),
    (
        "noop-limit",
        "session",
        "consecutive no-op abort threshold (<n>; blank resets)",
    ),
    (
        "provider",
        "session",
        "override the LLM provider for this session (<name> | off)",
    ),
    (
        "model",
        "session",
        "override the LLM model name for this session (<name> | off)",
    ),
    (
        "effort",
        "session",
        "reasoning effort for this session (low | medium | high | off)",
    ),
    (
        "llm",
        "session",
        "print the current provider / model / effort overrides",
    ),
    (
        "history",
        "session",
        "tasks typed in earlier sessions ([n] | clear)",
    ),
    ("quit", "session", "leave the session"),
];

/// The groups `/help` prints, in order.
const HELP_GROUPS: &[&str] = &["observe", "task control", "session"];

/// The closest session command to `name`, when it is close enough to be a typo.
///
/// At most two edits, so `/stat` suggests `/stats` while a random word gets no
/// guess at all.
fn suggest_command(name: &str) -> Option<&'static str> {
    let name = name.trim().trim_start_matches('/');
    if name.is_empty() {
        return None;
    }
    let mut best: Option<(usize, &'static str)> = None;
    for (command, _, _) in SESSION_HELP {
        let distance = edit_distance(name, command);
        if distance <= 2 && best.map(|(closest, _)| distance < closest).unwrap_or(true) {
            best = Some((distance, command));
        }
    }
    best.map(|(_, command)| command)
}

/// Levenshtein distance between two short strings, in characters.
fn edit_distance(left: &str, right: &str) -> usize {
    let left: Vec<char> = left.chars().collect();
    let right: Vec<char> = right.chars().collect();
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    let mut current = vec![0usize; right.len() + 1];
    for (row, left_char) in left.iter().enumerate() {
        current[0] = row + 1;
        for (column, right_char) in right.iter().enumerate() {
            let substitution = previous[column] + usize::from(left_char != right_char);
            current[column + 1] = substitution
                .min(previous[column + 1] + 1)
                .min(current[column] + 1);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()]
}

/// The longest prefix every candidate shares (in characters).
fn longest_common_prefix(candidates: &[String]) -> String {
    let Some(first) = candidates.first() else {
        return String::new();
    };
    let mut common: Vec<char> = first.chars().collect();
    for candidate in &candidates[1..] {
        let chars: Vec<char> = candidate.chars().collect();
        let keep = common
            .iter()
            .zip(chars.iter())
            .take_while(|(left, right)| left == right)
            .count();
        common.truncate(keep);
        if common.is_empty() {
            break;
        }
    }
    common.into_iter().collect()
}

/// Directories `token` could name — `/add-dir` takes an existing folder.
///
/// `~` expands like the command itself expands it, and every candidate ends with a
/// separator so repeated Tab walks down the tree.
fn directory_candidates(token: &str) -> Vec<String> {
    let expanded = if token == "~" || token.starts_with("~/") || token.starts_with("~\\") {
        match dirs::home_dir() {
            Some(home) => {
                let rest = token
                    .trim_start_matches('~')
                    .trim_start_matches(['/', '\\']);
                if rest.is_empty() {
                    format!("{}/", home.display())
                } else {
                    format!("{}/{rest}", home.display())
                }
            }
            None => token.to_string(),
        }
    } else {
        token.to_string()
    };
    // Split at the last separator: the left half is listed, the right half filters.
    let (directory_part, prefix) = match expanded.rfind(['/', '\\']) {
        Some(index) => (&expanded[..=index], &expanded[index + 1..]),
        None => ("", expanded.as_str()),
    };
    let directory = if directory_part.is_empty() {
        std::path::PathBuf::from(".")
    } else {
        std::path::PathBuf::from(directory_part)
    };
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut candidates: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            name.starts_with(prefix)
                .then(|| format!("{directory_part}{name}/"))
        })
        .collect();
    candidates.sort();
    candidates
}

/// `3 round(s) · 39 tool(s) · 54.4k tokens`, or `""` when nothing is known.
///
/// Each part appears only when it carries information: a run with no LLM round
/// (a coding task that never called the model) must not print `0 round(s)`.
fn format_run_cost(stats: &RunStats) -> String {
    let mut parts = Vec::new();
    if stats.rounds > 0 {
        parts.push(format!("{} round(s)", stats.rounds));
    }
    if stats.tool_calls > 0 {
        parts.push(format!("{} tool(s)", stats.tool_calls));
    }
    if stats.tokens_reported() {
        parts.push(format!("{} tokens", format_token_amount(stats.total_tokens)));
        // One extra token for the cache ratio: it is the part of the bill a
        // prompt-caching regression shows up in first.
        if let Some(ratio) = stats.cache_hit_ratio() {
            parts.push(format!("cache {:.0}%", ratio * 100.0));
        }
    }
    parts.join(" · ")
}

/// The cost chain of a finished task, or `""` when it cannot be had in time.
///
/// Only the human path asks: `--json` / `--quiet` never spend a request on a
/// line they do not print. Every failure — the 2s budget, a 404 from a backend
/// that predates the endpoint, an unparseable body — degrades to "no suffix"
/// instead of delaying or failing the completion (plan §四.7).
pub(crate) async fn terminal_cost_chain(client: &Client, base_url: &str, task_id: &str) -> String {
    if crate::quiet_active() || crate::json_active() {
        return String::new();
    }
    let Ok(response) = crate::http::get_command_stats_with_timeout(
        client,
        base_url,
        task_id,
        TERMINAL_STATS_BUDGET,
    )
    .await
    else {
        return String::new();
    };
    if !response.is_success() {
        return String::new();
    }
    match parse_task_stats(&response.body) {
        Ok(report) => format_run_cost(&report.stats),
        Err(_) => String::new(),
    }
}

/// The human-readable `/stats` block.
///
/// A few aligned lines rather than one long sentence: the point of the command is
/// comparing counters, and terminals wrap at 80–120 columns. Every line is
/// self-explanatory when copied out of context (a CI log keeps the numbers, not
/// the layout).
fn format_stats_report(report: &TaskStatsReport) -> Vec<String> {
    let header = match report.elapsed_ms {
        Some(duration_ms) => format!(
            "{} · {} · {}",
            report.task_id,
            report.status,
            format_run_duration(duration_ms)
        ),
        None => format!("{} · {}", report.task_id, report.status),
    };
    let stats = &report.stats;
    let mut lines = vec![header];

    lines.push(format!(
        "  llm     {} round(s) · {} request(s)",
        stats.rounds, stats.model_requests
    ));
    if stats.tokens_reported() {
        lines.push(format!(
            "  tokens  in {} · out {} · total {}",
            format_thousands(stats.input_tokens),
            format_thousands(stats.output_tokens),
            format_thousands(stats.total_tokens)
        ));
        // Prompt-cache efficiency, printed only when the provider reported it:
        // an unreported cache is unknown, not a 0% hit rate. `in` above is
        // cache-inclusive, so the ratio is `cached / in`.
        if let Some(ratio) = stats.cache_hit_ratio() {
            let mut cache = format!(
                "  cache   {} read",
                format_thousands(stats.cached_input_tokens)
            );
            if stats.cache_write_input_tokens > 0 {
                cache.push_str(&format!(
                    " · {} written",
                    format_thousands(stats.cache_write_input_tokens)
                ));
            }
            cache.push_str(&format!(" ({:.1}% hit)", ratio * 100.0));
            lines.push(cache);
        }
    } else if stats.model_requests > 0 {
        // The provider sends no usage block (a local model, a gateway that drops
        // it): the calls happened, the token numbers are unknown, not zero.
        lines.push("  tokens  not reported by the provider".to_string());
    } else {
        lines.push("  tokens  no model request yet".to_string());
    }

    let mut tools = format!(
        "  tools   {} call(s) · {} failed",
        stats.tool_calls, stats.tool_failures
    );
    let top = stats.top_tools(TOP_TOOLS);
    if !top.is_empty() {
        let rendered = top
            .iter()
            .map(|(tool, count)| format!("{tool} {count}"))
            .collect::<Vec<_>>()
            .join(", ");
        tools.push_str(&format!(" ({rendered})"));
    }
    lines.push(tools);

    // "tools ran, files changed" side by side: the earliest reliable sign of a run
    // that will not converge (issue #652). Printed only when the engine reported a
    // mutation gauge — a browsing task never does, and 0 there would be a lie.
    if let Some(mutations) = report.mutations {
        let mut files = format!("  files   {mutations} changed");
        if let Some(rounds) = report.read_only_rounds.filter(|rounds| *rounds > 0) {
            files.push_str(&format!(" · {rounds} round(s) without a change"));
        }
        if mutations == 0 && stats.tool_calls > 0 {
            files.push_str("  ⚠ tools ran but nothing was written — this run is not converging");
        }
        lines.push(files);
    }

    let mut steps = format!("  steps   {}", stats.events);
    if stats.dropped_events > 0 {
        steps.push_str(&format!(
            " ({} dropped from the buffer)",
            stats.dropped_events
        ));
    }
    if stats.steer_messages > 0 {
        steps.push_str(&format!(" · {} steering message(s)", stats.steer_messages));
    }
    lines.push(steps);

    if report.local {
        lines.push(
            "  ⚠ counted by this session from the steps it observed — the backend has no \
             statistics for this task, so a long run may undercount"
                .to_string(),
        );
    }
    lines
}

/// Keys worth showing on a tool-call line, in the order they are tried.
///
/// The line used to be one truncated JSON blob, so the selector or the URL — the
/// only parts a reader can act on — were buried under names and ids. Unknown
/// keys fall back to the compact blob: a call is never hidden because its shape
/// changed (format plan P0-3).
const TOOL_ARGUMENT_KEYS: &[&str] = &[
    "selector", "ref", "url", "path", "file", "args", "text", "query", "sql", "command",
];

/// Argument pairs shown before the rest is folded into `+N`.
const TOOL_ARGUMENT_PAIRS: usize = 3;

/// Cap on one rendered argument value.
const TOOL_ARGUMENT_VALUE: usize = 60;

/// `(selector="#accept", +2)` for a tool-call line; empty for `{}`.
fn format_tool_arguments(arguments: &str) -> String {
    let trimmed = arguments.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return String::new();
    }
    let compact = || format!("({})", truncate(trimmed, TOOL_ARGS_PREVIEW));
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) else {
        return compact();
    };
    if map.is_empty() {
        return String::new();
    }

    let mut pairs: Vec<String> = Vec::new();
    for key in TOOL_ARGUMENT_KEYS {
        let Some(value) = map.get(*key) else {
            continue;
        };
        pairs.push(format!("{key}={}", quote_argument(value)));
    }
    if pairs.is_empty() {
        // Nothing recognisable: keep the compact JSON so the call stays visible.
        return compact();
    }

    let hidden = map.len().saturating_sub(TOOL_ARGUMENT_PAIRS.min(pairs.len()));
    pairs.truncate(TOOL_ARGUMENT_PAIRS);
    let mut joined = pairs.join(", ");
    if hidden > 0 {
        joined.push_str(&format!(", +{hidden}"));
    }
    format!("({joined})")
}

/// One argument value: a JSON string in double quotes (an inner quote would end
/// the value early, so those become apostrophes), anything else as compact JSON.
fn quote_argument(value: &Value) -> String {
    match value {
        Value::String(text) => {
            let text = text.replace('"', "'");
            format!("\"{}\"", truncate(&text, TOOL_ARGUMENT_VALUE))
        }
        other => truncate(&other.to_string(), TOOL_ARGUMENT_VALUE),
    }
}

/// Truncate on a char boundary, appending an ellipsis when anything was cut.
pub(crate) fn truncate(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (index, ch) in text.chars().enumerate() {
        if index >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

/// Columns [text] occupies, ignoring ANSI escapes.
///
/// The time prefix is painted dim on a terminal, and the escape bytes take no
/// column: counting them would indent every continuation line too far.
fn display_width(text: &str) -> usize {
    let mut width = 0;
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            for next in chars.by_ref() {
                if next == 'm' {
                    break;
                }
            }
            continue;
        }
        width += 1;
    }
    width
}

/// Wrap a prose step line: the first line after [gutter], the rest indented to
/// the gutter's width.
///
/// A step line used to be whatever the model wrote, hard-wrapped by the
/// terminal — the continuation ran back to column 0 and read as a new step
/// (format plan P1-2).
fn wrap_with_gutter(text: &str, gutter: &str, width: usize) -> Vec<String> {
    let indent = display_width(gutter);
    let available = width.saturating_sub(indent).max(20);
    let mut lines = Vec::new();
    for (index, line) in crate::agent_result::wrap(text, available)
        .into_iter()
        .enumerate()
    {
        if index == 0 {
            lines.push(format!("{gutter}{line}"));
        } else if line.is_empty() {
            lines.push(String::new());
        } else {
            lines.push(format!("{}{line}", " ".repeat(indent)));
        }
    }
    if lines.is_empty() {
        lines.push(gutter.trim_end().to_string());
    }
    lines
}

// ---------------------------------------------------------------------------
// Follower
// ---------------------------------------------------------------------------

/// What one poll of a running task produced.
enum PollOutcome {
    Running,
    Done { status: String },
}

/// Follows one task: cursor, fallback mode, failure window and rendering.
struct TaskFollower {
    task_id: String,
    after: u64,
    events_supported: bool,
    /// When the current run of consecutive transport failures started.
    first_failure: Option<Instant>,
    /// Whether the "no events endpoint, falling back" notice was printed.
    fallback_noted: bool,
    last_status_line: Option<String>,
    renderer: Renderer,
    ndjson: bool,
    started: Instant,
    last_poll: Option<Instant>,
    /// Page size requested from `/events`, narrowed when a page cannot be parsed.
    ///
    /// A page that parses only partially is deterministic — the same cursor asks
    /// for the same bytes — so re-requesting it for the whole transient window
    /// can never succeed. Halving the page isolates the offending step, at which
    /// point the follower steps over it ([`Self::recover_unparseable_page`]).
    page_limit: usize,
    /// Steps stepped over because their page could not be parsed (for `/stats`
    /// honesty: this count is never inferred from the events that followed).
    skipped_steps: u64,
    /// Steps this follower observed, counted locally.
    ///
    /// The fallback behind `/stats`: a backend without the stats endpoint (or one
    /// whose run log expired) still gets a report, and this session's own tally is
    /// the only one available. It can undercount — steps evicted before this
    /// follower reached them are lost — which the report says out loud.
    observed: RunStats,
    /// When the last step arrived, rendered or not: the silence a heartbeat
    /// line reports.
    last_step_at: Instant,
    /// When the last heartbeat was printed, cleared by every new step so the
    /// next silence starts its own window.
    last_heartbeat_at: Option<Instant>,
    /// Whether the "you fell behind the retained window" notice was printed.
    ///
    /// One line per follower, not per page: a long sleep resumes once, and the
    /// `resynced` flag stays true only for the page that made up the gap.
    resync_noted: bool,
    /// Steering messages the backend has settled — delivered (`steer`) or reported
    /// undeliverable (`steering.undelivered`). The session subtracts this from the
    /// steers it sent to show how many are still waiting (`steer[2]> `).
    resolved_steers: u64,
    /// The last step worth naming in `/status`, and when it arrived.
    last_step: Option<String>,
}

impl TaskFollower {
    fn new(task_id: &str, ndjson: bool, color: bool, quiet: bool) -> Self {
        let started = Instant::now();
        Self {
            task_id: task_id.to_string(),
            after: 0,
            events_supported: true,
            first_failure: None,
            fallback_noted: false,
            last_status_line: None,
            renderer: Renderer::new(started, color, quiet),
            ndjson,
            started,
            last_poll: None,
            page_limit: EVENTS_PAGE_LIMIT,
            skipped_steps: 0,
            observed: RunStats::default(),
            last_step_at: started,
            last_heartbeat_at: None,
            resync_noted: false,
            resolved_steers: 0,
            last_step: None,
        }
    }

    /// A follower that starts from an existing cursor.
    ///
    /// Used when the session re-attaches to a task it stopped following (a
    /// steering line proved the task is alive): starting at 0 would replay up to
    /// a thousand retained steps, while the cursor the released follower stopped
    /// at shows exactly what happened since.
    fn at_cursor(task_id: &str, after: u64, ndjson: bool, color: bool, quiet: bool) -> Self {
        let mut follower = Self::new(task_id, ndjson, color, quiet);
        follower.after = after;
        follower
    }

    /// Spacing between polls: the events endpoint is a cheap cursor read; the
    /// status fallback is a heavier MCP call and is polled less often.
    fn poll_interval(&self) -> Duration {
        if self.events_supported {
            EVENT_POLL_INTERVAL
        } else {
            STATUS_POLL_INTERVAL
        }
    }

    fn due(&self) -> bool {
        match self.last_poll {
            None => true,
            Some(at) => at.elapsed() >= self.poll_interval(),
        }
    }

    /// Fetch and render everything new. Returns the task's terminal state when
    /// it has one.
    async fn poll(&mut self, client: &Client, base_url: &str) -> Result<PollOutcome, String> {
        // The interactive loop ticks at one rate; the follower decides whether a
        // poll is actually due (the status fallback must not hammer the backend).
        if !self.due() {
            return Ok(PollOutcome::Running);
        }
        self.last_poll = Some(Instant::now());

        if !self.events_supported {
            return self.poll_status(client, base_url).await;
        }

        let response = match get_command_events(
            client,
            base_url,
            &self.task_id,
            self.after,
            self.page_limit,
        )
        .await
        {
            Ok(response) => response,
            Err(error) => return self.tolerate_transient(client, base_url, error).await,
        };

        if response.is_missing_endpoint() {
            // A 404 is also how an unknown task id answers, so do not claim the
            // backend is old yet — the status probe below tells them apart (and
            // prints the fallback notice only for a real task).
            self.events_supported = false;
            return self.poll_status(client, base_url).await;
        }
        if !response.is_success() {
            return self
                .tolerate_transient(
                    client,
                    base_url,
                    format!(
                        "the events endpoint answered HTTP {}: {}",
                        response.status,
                        truncate(response.body.trim(), 200)
                    ),
                )
                .await;
        }

        let page = match parse_events_page(&response.body) {
            Ok(page) => page,
            // A 200 the parser rejects is not a transport problem: the page is
            // deterministic, so retrying it unchanged never helps. Recover from
            // it instead of blocking the live view for the whole retry window.
            Err(error) => return self.recover_unparseable_page(client, base_url, &response.body, error).await,
        };
        self.first_failure = None;
        // Back off the narrowing now that pages parse again: a long coding run
        // must not stay limited to the one step that isolated a bad page.
        self.page_limit = self.page_limit.saturating_mul(2).min(EVENTS_PAGE_LIMIT);
        self.note_resync(&page);
        for event in &page.events {
            self.emit(event);
        }
        self.after = page.next_seq.max(self.after);

        if page.done {
            return Ok(PollOutcome::Done {
                status: page.status,
            });
        }
        Ok(PollOutcome::Running)
    }

    /// Recover from a `200` whose body does not parse as the events page.
    ///
    /// Three things produce such a body: a proxy error page, a truncated
    /// response, and — the case behind
    /// [issue #620](https://github.com/platonai/Browser4/issues/620) — one step
    /// whose preview cannot be represented as strict JSON (an unpaired surrogate
    /// that the backend's serializer escaped as `\uD83D`, which strict parsers
    /// such as the CLI's `serde_json` reject with "unexpected end of hex
    /// escape").
    ///
    /// Waiting cannot fix any of them: the cursor has not moved, so the next
    /// poll asks for the very same bytes. Narrow the page until the offending
    /// step stands alone, then step over that single step using the `nextSeq`
    /// the body still carries — losing one preview line instead of the live view
    /// of a task that keeps running for another hour.
    async fn recover_unparseable_page(
        &mut self,
        client: &Client,
        base_url: &str,
        body: &str,
        error: String,
    ) -> Result<PollOutcome, String> {
        if self.page_limit > 1 {
            if self.page_limit == EVENTS_PAGE_LIMIT
                && notice_enabled(self.ndjson, self.renderer.quiet)
            {
                self.renderer.print(&format!(
                    "{}   … {error} (narrowing to a smaller page)",
                    self.renderer.time_prefix()
                ));
            }
            self.page_limit = (self.page_limit / 2).max(1);
            return Ok(PollOutcome::Running);
        }

        // One step per page and it still does not parse: the step itself is
        // unreadable. `nextSeq` is serialized before `events`, so a body broken
        // inside the step still advertises a cursor — move past it.
        let Some(next) = parse_next_seq(body).filter(|next| *next > self.after) else {
            // No usable cursor either (a proxy error page, a truncated body):
            // that IS an outage, so fall back to the transient-failure window.
            return self.tolerate_transient(client, base_url, error).await;
        };
        self.after = next;
        self.page_limit = EVENTS_PAGE_LIMIT;
        self.skipped_steps += 1;
        if notice_enabled(self.ndjson, self.renderer.quiet) {
            self.renderer.print(&format!(
                "{}   … skipped 1 unreadable step (up to seq {next}): {error}",
                self.renderer.time_prefix()
            ));
        }
        Ok(PollOutcome::Running)
    }

    /// Status-only progress: what `agent run --wait` always did, kept so an
    /// older backend still shows *something* live.
    async fn poll_status(
        &mut self,
        client: &Client,
        base_url: &str,
    ) -> Result<PollOutcome, String> {
        let body = match get_command_status(client, base_url, &self.task_id).await {
            Ok(body) => body,
            Err(error) => return self.tolerate_transient(client, base_url, error).await,
        };
        let progress = parse_status_progress(&body);
        self.first_failure = None;

        // The backend has no record of the id: stop instead of polling forever,
        // and do NOT claim the events endpoint is missing (a typo'd id and an old
        // backend both answer 404).
        if progress.not_found {
            return Err(format!(
                "No agent task found with id '{}'. It may have expired, been cleared, \
                 or the backend may have restarted.",
                self.task_id
            ));
        }

        if !self.events_supported && !self.fallback_noted {
            self.fallback_noted = true;
            self.note_fallback();
        }

        // NDJSON is machine output end to end: a prose progress line would make
        // the stream unparseable, and in fallback mode there are no step events
        // to emit instead.
        let line = if self.ndjson {
            None
        } else {
            progress
                .message
                .clone()
                .map(|message| {
                    let tools = if progress.tools > 0 {
                        format!(" ({} step(s))", progress.tools)
                    } else {
                        String::new()
                    };
                    format!(
                        "{} {} {}",
                        self.renderer.time_prefix(),
                        truncate(&message, MODEL_TEXT_PREVIEW),
                        tools
                    )
                })
                .filter(|line| self.last_status_line.as_deref() != Some(line.as_str()))
        };
        if let Some(line) = line {
            self.last_status_line = Some(line.clone());
            self.renderer.print(&line);
        }

        if progress.done {
            return Ok(PollOutcome::Done {
                status: progress.word,
            });
        }
        Ok(PollOutcome::Running)
    }

    /// Report a cursor that fell behind the backend's retained step window.
    ///
    /// Until the backend started sending `resynced`, a follower that slept past the
    /// 1000-step buffer got an empty page with an unchanged cursor — the same answer as
    /// "no new steps" — so it silently lost a stretch of the run and could conclude the
    /// agent had stalled (issue #652, P0-D). One notice per follower: the flag is only
    /// true for the page that made up the gap, and repeating it on every poll would bury
    /// the steps it is describing.
    fn note_resync(&mut self, page: &EventsPage) {
        if !page.resynced || self.resync_noted {
            return;
        }
        self.resync_noted = true;
        if self.ndjson {
            // Machine output end to end: a prose warning would break the stream, so the
            // gap travels as a step-shaped record with the facts in `detail`.
            let marker = json!({
                "taskId": self.task_id,
                "type": "events.resynced",
                "firstRetainedSeq": page.first_retained_seq,
                "dropped": page.dropped,
                "after": self.after,
            });
            crate::print_stdout_line(&marker.to_string());
            return;
        }
        if !notice_enabled(self.ndjson, self.renderer.quiet) {
            return;
        }
        self.renderer.print(&format!(
            "{}   ⚠ fell behind the retained step window — {} step(s) dropped, resumed at seq {}",
            self.renderer.time_prefix(),
            page.dropped,
            page.first_retained_seq
        ));
    }

    fn emit(&mut self, event: &TaskEvent) {
        // Any step — rendered or not — ends the current silence window.
        self.last_step_at = Instant::now();
        self.last_heartbeat_at = None;
        // Local tally for `/stats` against a backend that serves no counters.
        // Counted in both output modes: `/stats` must answer the same whether
        // the steps were rendered or streamed as NDJSON.
        self.observed.observe(event);
        // A steering line is settled when it is delivered or declared
        // undeliverable: the prompt's pending count is what the user is watching.
        if matches!(event.kind.as_str(), "steer" | "steering.undelivered") {
            self.resolved_steers = self.resolved_steers.saturating_add(1);
        }
        if let Some(label) = event.status_label() {
            self.last_step = Some(label);
        }
        if self.ndjson {
            let line = event.to_json(&self.task_id).to_string();
            crate::print_stdout_line(&line);
        } else {
            self.renderer.render(event);
        }
    }

    /// Print a liveness line when the run has been silent long enough.
    ///
    /// A single slow tool (three minutes inside one `b4.run`) used to look
    /// exactly like a hang: nothing was printed in between. Called from both
    /// polling loops — the time-based constants make a 400 ms tick cheap.
    fn emit_heartbeat(&mut self) {
        if !self.heartbeats_enabled() {
            return;
        }
        let now = Instant::now();
        let silent_for = now.saturating_duration_since(self.last_step_at);
        let since_last = self
            .last_heartbeat_at
            .map(|at| now.saturating_duration_since(at));
        if !heartbeat_due(silent_for, since_last) {
            return;
        }
        self.last_heartbeat_at = Some(now);
        let line = heartbeat_line(&self.renderer.time_prefix(), self.observed.events, silent_for);
        self.renderer.print(&line);
    }

    /// Heartbeats need a human watching: a terminal, not `--quiet` (nor a session
    /// `/quiet`), and not `--ndjson`.
    fn heartbeats_enabled(&self) -> bool {
        self.renderer.color && !self.renderer.quiet && !self.ndjson
    }

    fn note_fallback(&self) {
        if !notice_enabled(self.ndjson, self.renderer.quiet) {
            return;
        }
        self.renderer.print(&format!(
            "{} this backend has no events endpoint — falling back to status polling",
            self.renderer.time_prefix()
        ));
    }

    async fn tolerate_transient(
        &mut self,
        client: &Client,
        base_url: &str,
        error: String,
    ) -> Result<PollOutcome, String> {
        let now = Instant::now();
        let first_failure = self.first_failure.is_none();
        let since = *self.first_failure.get_or_insert(now);
        let failing_for = now.duration_since(since);
        if failing_for >= TRANSIENT_FAILURE_WINDOW {
            // One probe, exactly when the cause is about to be reported: telling a user
            // "the task may still be running" when the backend process is gone is the
            // wrong instruction, and it is the case that wastes a whole sample.
            let liveness = probe_backend_liveness(client, base_url).await;
            return Err(give_up_message(&self.task_id, failing_for, &error, liveness));
        }
        // One notice per outage, and only on a human-facing stream: NDJSON must
        // stay parseable line by line.
        if first_failure && notice_enabled(self.ndjson, self.renderer.quiet) {
            self.renderer.print(&format!(
                "{}   … {error} (retrying for up to {}s)",
                self.renderer.time_prefix(),
                TRANSIENT_FAILURE_WINDOW.as_secs()
            ));
        }
        Ok(PollOutcome::Running)
    }

    /// Re-arm the outage window after the caller decided the task is worth
    /// following anyway.
    ///
    /// The window exists to bound a one-shot `--follow`; in an interactive
    /// session the user is the bound, and abandoning a task that still runs is
    /// what made `agent run -i` go silent after a backend hiccup.
    fn resume(&mut self) {
        self.first_failure = None;
    }

    fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }
}

/// Options of the one-shot `agent run --follow` mode.
pub struct FollowOptions {
    /// Emit one JSON object per step instead of human-readable lines.
    pub ndjson: bool,
    /// Optional cap on the follow window (seconds); `None` follows until the
    /// task ends.
    pub wait_timeout: Option<u64>,
}

/// Follow a submitted task until it reaches a terminal state.
///
/// Prints the steps as they happen, then the result (or the failure reason) the
/// same way `agent run --wait` does. Ctrl+C cancels the task instead of leaving
/// it running in the background — the interactive counterpart of
/// `agent cancel <id>`.
pub async fn follow_task(
    client: &Client,
    base_url: &str,
    task_id: &str,
    options: FollowOptions,
) -> Result<(), String> {
    let mut follower = TaskFollower::new(task_id, options.ndjson, color_enabled(), quiet_enabled());
    let timeout = options.wait_timeout.map(Duration::from_secs);
    let mut ctrl_c = Box::pin(tokio::signal::ctrl_c());
    // The combined "waiting for you" line: the status envelope carries the question, the
    // access view carries pending approvals, and both are read on their own slower cadence
    // so following a long task does not double the poll rate.
    let mut announced_waiting: Option<String> = None;
    let mut last_waiting_poll: Option<Instant> = None;
    let mut last_status_body = String::new();
    let mut last_access_body: Option<String> = None;

    loop {
        if let Some(timeout) = timeout {
            if follower.elapsed() > timeout {
                // The task is still alive server-side: keep it tracked as
                // processing, exactly like the `--wait` timeout path, so a later
                // `agent list` / `agent status` can pick it up.
                let _ = crate::state::update_async_task_status(task_id, "processing", None);
                return Err(format!(
                    "Agent task {} timed out after {}s. Use 'agent status {}' to check later.",
                    task_id,
                    follower.elapsed().as_secs(),
                    task_id
                ));
            }
        }

        match follower.poll(client, base_url).await? {
            PollOutcome::Running => {}
            PollOutcome::Done { status } => {
                return print_completion(client, base_url, &mut follower, &status, options.ndjson)
                    .await;
            }
        }
        follower.emit_heartbeat();

        // A run parked on the operator keeps reporting `running`; name both channels (and
        // the commands that unblock it) once per change, never once per poll. NDJSON is
        // machine output, so the notice is dropped there.
        let now = Instant::now();
        if last_waiting_poll.map_or(true, |at| now.duration_since(at) >= Duration::from_secs(5)) {
            last_waiting_poll = Some(now);
            if let Ok(status_body) = get_command_status(client, base_url, task_id).await {
                last_status_body = status_body;
            }
            // Keep the last known view when the endpoint is slow: one transient failure must
            // not flicker the line from "2 approvals" to "nothing".
            if let Ok(response) = get_agent_access_view_with_timeout(
                client,
                base_url,
                task_id,
                ACCESS_POLL_TIMEOUT,
            )
            .await
            {
                if response.is_success() {
                    last_access_body = Some(response.body);
                }
            }
            let waiting = crate::agent_waiting::WaitingView::parse(
                &last_status_body,
                last_access_body.as_deref(),
            );
            if crate::agent_waiting::is_terminal(&last_status_body) || waiting.is_idle() {
                announced_waiting = None;
            } else {
                let signature = waiting.signature();
                if announced_waiting.as_deref() != Some(signature.as_str()) {
                    if notice_enabled(options.ndjson, follower.renderer.quiet) {
                        for line in waiting.lines(task_id) {
                            crate::print_stdout_line(&line);
                        }
                    }
                    announced_waiting = Some(signature);
                }
            }
        }

        tokio::select! {
            _ = tokio::time::sleep(follower.poll_interval()) => {}
            _ = ctrl_c.as_mut() => {
                let outcome = cancel_task(client, base_url, task_id).await;
                let _ = crate::state::update_async_task_status(task_id, "cancelled", None);
                if options.ndjson {
                    crate::print_stdout_line(
                        &json!({ "taskId": task_id, "type": "task.cancelled", "message": outcome })
                            .to_string(),
                    );
                } else {
                    follower.renderer.print(&format!(
                        "{} ⏹ {outcome}",
                        follower.renderer.time_prefix()
                    ));
                }
                // Exit 130 (via the sentinel), not 0: the wait was interrupted, so it produced no
                // result. The outcome line above is already printed, so the code travels alone.
                return Err(crate::AGENT_RUN_INTERRUPTED.to_string());
            }
        }
    }
}

/// Keep the local task list in sync with what the follower just saw.
///
/// `agent run --wait` has always done this; a follower that skipped it left a
/// finished task looking `processing` to every local reader until the next
/// backend refresh.
fn track_terminal(task_id: &str, status: &str) {
    let word = match status {
        "cancelled" => "cancelled",
        "done" => "completed",
        _ => "failed",
    };
    let _ = crate::state::update_async_task_status(task_id, word, None);
}

/// Print the terminal line and the task's result; non-zero exit on failure.
async fn print_completion(
    client: &Client,
    base_url: &str,
    follower: &mut TaskFollower,
    status: &str,
    ndjson: bool,
) -> Result<(), String> {
    let elapsed = follower.elapsed();
    track_terminal(&follower.task_id, status);
    // An unreadable step is skipped so the stream survives it; say so once the
    // task ends instead of leaving a silent gap in the log.
    if follower.skipped_steps > 0 && notice_enabled(ndjson, follower.renderer.quiet) {
        follower.renderer.print(&format!(
            "{}   … {} step(s) could not be displayed and were skipped",
            follower.renderer.time_prefix(),
            follower.skipped_steps
        ));
    }
    match status {
        "done" => {
            let result = get_command_result(client, base_url, &follower.task_id).await?;
            // Parity with `--wait`: a `--json` caller gets the payload in the
            // envelope, not only the human lines (which are suppressed there).
            crate::json_field("raw", crate::json_text_or_value(&result));
            if ndjson {
                crate::print_stdout_line(
                    &json!({
                        "taskId": follower.task_id,
                        "type": "task.result",
                        "status": "done",
                        "elapsedMs": elapsed.as_millis() as u64,
                        "result": crate::json_text_or_value(&result),
                    })
                    .to_string(),
                );
            } else {
                let cost =
                    terminal_cost_chain(client, base_url, &follower.task_id).await;
                follower.renderer.print(&terminal_status_line(
                    TerminalStatus::Completed,
                    elapsed,
                    &follower.task_id,
                    &cost,
                    None,
                ));
                // The payload is an envelope with a `result` object: print its
                // sections, not the raw JSON (see `agent_result`).
                let lines = crate::agent_result::render_result_text(
                    &follower.task_id,
                    &result,
                    &crate::agent_result::RenderOptions::default()
                        .with_color(follower.renderer.color)
                        .with_full(crate::pretty_active())
                        // `--follow` is a one-shot run: there is no `/result`
                        // prompt to type at, so name the command that works.
                        .with_json_hint(format!(
                            "agent result {} --json",
                            follower.task_id
                        )),
                );
                if !lines.is_empty() {
                    follower.renderer.print("");
                    for line in &lines {
                        follower.renderer.print(line);
                    }
                }
            }
            Ok(())
        }
        "cancelled" => {
            if !ndjson {
                let suffix = if follower.observed.tool_calls > 0 {
                    format!("{} tool(s)", follower.observed.tool_calls)
                } else {
                    String::new()
                };
                follower.renderer.print(&terminal_status_line(
                    TerminalStatus::Cancelled,
                    elapsed,
                    &follower.task_id,
                    &suffix,
                    None,
                ));
            }
            Err(format!(
                "Agent task {} was cancelled. Use 'agent status {}' to see its final state.",
                follower.task_id, follower.task_id
            ))
        }
        _ => {
            let progress = status_failure_progress(client, base_url, &follower.task_id).await;
            let reason = progress
                .as_ref()
                .and_then(|progress| progress.message.clone())
                .unwrap_or_else(|| "the task reported failure".to_string());
            if ndjson {
                crate::print_stdout_line(
                    &terminal_failure_event(&follower.task_id, status, progress.as_ref(), &reason)
                        .to_string(),
                );
            } else {
                // The human line names the machine code too: `TOKEN_BUDGET` tells a
                // reader more than the sentence, and it is what `--resume` needs.
                let detail = failure_detail(progress.as_ref()).unwrap_or_else(|| reason.clone());
                follower.renderer.print(&terminal_status_line(
                    TerminalStatus::Failed,
                    elapsed,
                    &follower.task_id,
                    "",
                    Some(&truncate(&detail, RESULT_PREVIEW)),
                ));
                if let Some(hint) = resume_hint_line(&follower.task_id, progress.as_ref()) {
                    follower.renderer.print(&hint);
                }
            }
            Err(format!("Agent task failed: {reason}"))
        }
    }
}

/// The failure details of a task, from its status envelope.
async fn status_failure_progress(
    client: &Client,
    base_url: &str,
    task_id: &str,
) -> Option<StatusProgress> {
    let body = get_command_status(client, base_url, task_id).await.ok()?;
    Some(parse_status_progress(&body))
}

/// The synthesized last line of an `--ndjson` run that failed.
///
/// The follower streams the backend's own `task.failed` step (which carries
/// `errorCode`/`resumable`), then prints this line as the run's final word.
/// Machine consumers read the last event, so it must carry the same failure
/// semantics instead of only a sentence.
fn terminal_failure_event(
    task_id: &str,
    status: &str,
    progress: Option<&StatusProgress>,
    reason: &str,
) -> Value {
    let mut event = json!({
        "taskId": task_id,
        "type": "task.failed",
        "status": status,
        "message": reason,
    });
    if let Some(code) = progress.and_then(|progress| progress.error_code.clone()) {
        event["errorCode"] = json!(code);
    }
    if let Some(resumable) = progress.and_then(|progress| progress.resumable) {
        event["resumable"] = json!(resumable);
    }
    event
}

/// Cancel a task and describe the outcome in one line.
///
/// Shared by every wait path (`-i`, `--follow`, `--wait`) so an interrupt produces the same
/// request and the same wording: the task lives in the backend, so a local exit alone would leave
/// it running (observed 2026-11-19: a killed CLI kept burning model rounds to completion).
pub(crate) async fn cancel_task(client: &Client, base_url: &str, task_id: &str) -> String {
    match cancel_command_task(client, base_url, task_id).await {
        Ok(response) if response.is_success() => {
            let parsed: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
            if parsed
                .get("cancelled")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                format!("Agent task {task_id} cancelled.")
            } else {
                let reason = parsed
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("the task was not running");
                format!("Agent task {task_id} was not cancelled: {reason}")
            }
        }
        Ok(response) => format!(
            "Could not cancel agent task {task_id}: HTTP {}",
            response.status
        ),
        Err(error) => format!("Could not cancel agent task {task_id}: {error}"),
    }
}

/// Whether human output may carry ANSI: a terminal, and neither `--quiet` nor
/// `--json`, and `NO_COLOR` unset. Shared with `main.rs`'s `agent result` /
/// `agent run --wait` payload rendering so the entry points colour identically.
pub(crate) fn color_enabled() -> bool {
    color_enabled_for(
        io::stdout().is_terminal(),
        crate::quiet_active(),
        crate::json_active(),
        no_color_requested(),
    )
}

/// The predicate behind [`color_enabled`], pure so it needs no terminal and no
/// environment to test (format plan P1-10).
///
/// `NO_COLOR` is the cross-tool convention (<https://no-color.org>): any
/// non-empty value disables ANSI even on a terminal, because "I can see colour"
/// and "I want colour" are different questions.
fn color_enabled_for(is_tty: bool, quiet: bool, json: bool, no_color: bool) -> bool {
    is_tty && !quiet && !json && !no_color
}

/// Whether the environment asks for no ANSI at all.
fn no_color_requested() -> bool {
    std::env::var_os("NO_COLOR")
        .map(|value| !value.is_empty())
        .unwrap_or(false)
}

fn quiet_enabled() -> bool {
    crate::quiet_active()
}

/// The lines reporting a task's still-pending access requests.
///
/// Empty when nothing is pending (nothing to say). `session_alive` decides the
/// hint: a live session answers with `/approve <id>`, a session that is leaving
/// can only name the REST call — the request outlives the prompt.
fn pending_access_lines(task_id: &str, view: &Value, session_alive: bool) -> Vec<String> {
    let Some(pending) = view.get("pending").and_then(|value| value.as_array()) else {
        return Vec::new();
    };
    if pending.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![format!(
        "⚠ task {task_id} has {} pending access request(s):",
        pending.len()
    )];
    for request in pending {
        let request_id = string_field(request, "requestId").unwrap_or_default();
        let effect = string_field(request, "effect").unwrap_or_default();
        let target = string_field(request, "target").unwrap_or_default();
        if session_alive {
            lines.push(format!(
                "  {request_id} · {effect} {target} — /approve {request_id} · /deny {request_id}"
            ));
        } else {
            let endpoint = format!("/api/agent/{task_id}/access/{request_id}/approve");
            lines.push(format!(
                "  {request_id} · {effect} {target} — POST {endpoint}"
            ));
        }
    }
    lines
}

// ---------------------------------------------------------------------------
// Interactive session
// ---------------------------------------------------------------------------

/// The base session id of this process's interactive session.
///
/// `agent run -i` without `-s` and without a recorded session used to submit **no**
/// `sessionId`, which the backend resolves to its shared DEFAULT session: two
/// unrelated interactive sessions (or a session-less `agent run`) then inherited each
/// other's `## Session context` block and queued behind each other. A per-process base
/// keeps them isolated, is short enough to read in the banner and to pass back as
/// `-s`, and is the key the backend persists the session's context under.
///
/// Derived from the process id and the start time with the `sha2` dependency the CLI
/// already has (no new crates), so a restarted CLI gets a fresh session instead of
/// inheriting a dead one — pid reuse alone cannot alias it.
fn interactive_session_base() -> &'static str {
    use sha2::{Digest, Sha256};
    use std::time::{SystemTime, UNIX_EPOCH};

    static BASE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    BASE.get_or_init(|| {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let mut hasher = Sha256::new();
        hasher.update(std::process::id().to_le_bytes());
        hasher.update(nanos.to_le_bytes());
        let digest = hasher.finalize();
        let suffix: String = digest.iter().take(3).map(|byte| format!("{byte:02x}")).collect();
        format!("interactive-{suffix}")
    })
}

/// How long the backend keeps an idle session's conversation by default
/// (`browser4.agent.session.contextTtlMinutes`, 720 minutes).
///
/// The CLI only uses it to be honest about a resumed session: `/new` and the
/// per-session id make the conversation resumable, but the context itself is the
/// backend's to keep.
const INTERACTIVE_CONTEXT_TTL_MINUTES: i64 = 12 * 60;

/// How long ago an interactive-session record was written, when its timestamp
/// parses.
fn recorded_age(recorded_at: &str) -> Option<chrono::Duration> {
    let recorded = chrono::DateTime::parse_from_rfc3339(recorded_at).ok()?;
    Some(chrono::Utc::now().signed_duration_since(recorded.with_timezone(&chrono::Utc)))
}

/// Which recorded session an interactive start resumes, if any.
///
/// `--continue` and `-s <name>` contradict each other — one resumes the recorded
/// session, the other names a different one — so the pair is refused instead of
/// silently running the task in a session the user did not mean.
fn resolve_continued_session(
    continue_session: bool,
    session_name: Option<&str>,
    recorded: Option<crate::state::InteractiveSessionNote>,
) -> Result<Option<crate::state::InteractiveSessionNote>, String> {
    if !continue_session {
        return Ok(None);
    }
    if session_name.is_some() {
        return Err(
            "--continue resumes the recorded interactive session: drop -s, or pass the id it \
             printed with -s"
                .to_string(),
        );
    }
    Ok(recorded)
}

/// The interactive session state: the task in flight (if any) plus the
/// per-session knobs `/coding` and `/noop-limit` change.
struct Repl {
    client: Client,
    base_url: String,
    session_name: Option<String>,
    /// The CLI's recorded session id for generation 0 (see
    /// [`crate::resolve_agent_session_id`]).  Kept separate from
    /// [`Self::session_name`] because the state holds the id the backend really
    /// allocated, while `-s <name>` may still be a name the backend never saw —
    /// forwarding the name then created a second session (and a second browser).
    initial_session_id: Option<String>,
    generation: u32,
    engine: String,
    noop_limit: Option<i64>,
    coding: bool,
    fresh_workspace: bool,
    shared_workspace: bool,
    /// `--workspace <dir>`: every task of this session runs in that directory, in place
    /// (the absolute path the command definition resolved). `None` keeps the per-task
    /// workspace.
    workspace: Option<String>,
    /// Per-task token budget (`--token-budget`); `None` keeps the server default.
    token_budget: Option<i64>,
    /// Access preset for this REPL's tasks (`--access`); `None` keeps the
    /// server-wide `browser4.agent.access` default.
    access: Option<String>,
    /// Extra folders granted to every task of this session (`--add-dir`,
    /// repeatable); empty keeps the workspace-only boundary. Each value is the
    /// absolute path the command definition resolved.
    add_dirs: Vec<String>,
    /// `--unrestricted`: every task this session submits runs with the current
    /// OS user's own permissions. Opt-in per session, never defaulted.
    unrestricted: bool,
    tty: bool,
    quiet: bool,
    /// `/verbose on`: the step renderer also shows round markers and fast
    /// successful tools.
    verbose: bool,
    /// `/intent off`: stop asking the backend for the model's per-step purpose line
    /// and stop rendering it. The switch is sent with every submitted task, because
    /// turning it off is also what removes the instruction (and its token cost).
    show_intent: bool,
    /// The explicit `/intent on|off` the user asked for, sent verbatim so that `on`
    /// also overrides a backend default of off; `None` means "never touched it, keep
    /// the server default".
    intent_override: Option<bool>,
    /// `/tools off`: hide the tool call/result lines, keeping only the intent (or
    /// model) lines and the events that are always printed.
    show_tool_calls: bool,
    current: Option<TaskFollower>,
    last_task: Option<String>,
    /// Session generation [Self::last_task] was started in.
    ///
    /// `/new` bumps the generation to start a fresh agent context; a task from the
    /// previous one is not steered by a line typed afterwards, because "the next
    /// task starts a fresh context" is exactly what the user asked for.
    last_task_generation: u32,
    /// Cursor of the last finished task, so `/events` can show its newest steps
    /// instead of the oldest page.
    last_task_seq: u64,
    /// Locally counted statistics of the last finished task, kept so `/stats`
    /// can answer after its follower is gone (the fallback for a backend without
    /// the stats endpoint).
    last_local_stats: Option<TaskStatsReport>,
    /// Every task this session released, in order — the `tasks` array of the
    /// `-i --json` envelope. The scalar `task_id` / `raw` / `stats` fields keep
    /// describing only the last task, as they always did (format plan P0-5).
    tasks_json: Vec<Value>,
    prompt_pending: bool,
    /// Suggested follow-ups of the last task, shown as a numbered block. A bare
    /// number typed at the prompt selects one; any other input clears the block.
    next_actions: Vec<NextAction>,
    /// The task text the last task was started with, so a predicted follow-up can
    /// refer to the work the user actually asked for.
    last_task_text: Option<String>,
    /// Whether the last task ran as a coding task (decides which follow-ups fit: a
    /// browsing run leaves findings, a coding run leaves files).
    last_task_coding: bool,
    /// What the last task's payload said (files, findings, problems, the model's own
    /// suggested next steps) — the evidence the follow-up block is predicted from.
    last_digest: crate::agent_result::ResultDigest,
    /// `/rewind <task-id>`: the next task continues the session's conversation from the
    /// point where that task began. Consumed by [`Repl::start_task`], so it applies to
    /// exactly one submission.
    pending_rewind: Option<String>,
    /// The terminal console of this session, set by [`Repl::run`] when one owns the
    /// prompt line. `/history` reads (and clears) the persisted list through it.
    console: Option<Arc<Console>>,
    /// Steering lines the backend accepted for the running task. The follower's
    /// `steer` / `steering.undelivered` events settle them, so the prompt can say
    /// how many are still waiting to be seen (`steer[2]> `).
    accepted_steers: u64,
    /// Access requests still pending on the running task — what turns the prompt
    /// into `steer!> ` and makes `/approve` the next thing to type.
    access_pending: usize,
    /// Requests already announced, so the periodic poll prints each one once.
    access_seen: HashSet<String>,
    /// When the access view was last read (the poll is throttled).
    last_access_poll: Option<Instant>,
    /// Whether this session continues one an earlier process started
    /// (`agent run -i --continue`).
    resumed: bool,
    /// When that earlier session was last used (RFC 3339), for the age warning.
    resumed_at: Option<String>,
    // --- LLM overrides (session-wide, every task inherits until changed) ---
    /// `/provider <name>`: LLM provider override for all subsequent tasks of this
    /// session (e.g. `deepseek`, `openrouter`, `openai`, `anthropic`, `moonshot`).
    /// `None` means "use the backend default"; `Some("")` is never set (blank is
    /// normalized to `None` on parse).
    provider_override: Option<String>,
    /// `/model <name>`: LLM model name override for all subsequent tasks.
    /// `None` means "use the provider's defaultModel".
    model_override: Option<String>,
    /// `/effort <low|medium|high|off>`: reasoning effort / thinking intensity.
    /// Only affects models that support it; unsupported values are ignored silently
    /// by the backend. `None` means "use the model's default behaviour".
    reasoning_effort_override: Option<String>,
}

impl Repl {
    fn new(
        client: &Client,
        base_url: &str,
        params: &Value,
        session_name: Option<&str>,
    ) -> Self {
        let engine = params
            .get("engine")
            .and_then(|v| v.as_str())
            .unwrap_or("cli")
            .to_string();
        let noop_limit = params.get("noopLimit").and_then(|v| v.as_i64());
        let coding = params
            .get("coding")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let fresh_workspace = params
            .get("freshWorkspace")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let shared_workspace = params
            .get("sharedWorkspace")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let workspace = params
            .get("workspace")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|dir| !dir.is_empty())
            .map(str::to_string);
        let access = params
            .get("access")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let token_budget = params.get("tokenBudget").and_then(|v| v.as_i64());
        let add_dirs = crate::add_dirs_of(params.get("addDirs"));
        let unrestricted = params
            .get("unrestricted")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        Self {
            client: client.clone(),
            base_url: base_url.to_string(),
            session_name: session_name.map(str::to_string),
            initial_session_id: None,
            generation: 0,
            engine,
            noop_limit,
            coding,
            fresh_workspace,
            shared_workspace,
            workspace,
            token_budget,
            access,
            add_dirs,
            unrestricted,
            tty: io::stdin().is_terminal(),
            quiet: quiet_enabled(),
            verbose: false,
            show_intent: true,
            intent_override: None,
            show_tool_calls: true,
            current: None,
            last_task: None,
            last_task_generation: 0,
            last_task_seq: 0,
            last_local_stats: None,
            tasks_json: Vec::new(),
            prompt_pending: true,
            next_actions: Vec::new(),
            last_task_text: None,
            last_task_coding: false,
            last_digest: crate::agent_result::ResultDigest::default(),
            pending_rewind: None,
            console: None,
            accepted_steers: 0,
            access_pending: 0,
            access_seen: HashSet::new(),
            last_access_poll: None,
            resumed: false,
            resumed_at: None,
            // LLM overrides — read from `agent run -i --provider/--model/--effort`.
            // Blank strings are normalized to `None` (the backend default).
            provider_override: params
                .get("providerName")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            model_override: params
                .get("modelName")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            reasoning_effort_override: params
                .get("reasoningEffort")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        }
    }

    /// Pin the generation-0 session to the CLI's recorded session id.
    ///
    /// Kept out of [`Repl::new`] so tests (and `/new`) never depend on whatever
    /// session happens to be recorded on this machine.
    fn with_initial_session(mut self, initial_session_id: Option<String>) -> Self {
        self.initial_session_id = initial_session_id;
        self
    }

    /// Mark this session as the continuation of one an earlier process started.
    ///
    /// `recorded_at` is that process's timestamp: it is what the age warning is
    /// derived from, because the backend drops an idle session's conversation after
    /// `browser4.agent.session.contextTtlMinutes` (12 h by default).
    fn with_resumed(mut self, recorded_at: Option<String>) -> Self {
        self.resumed = recorded_at.is_some();
        self.resumed_at = recorded_at;
        self
    }

    /// Remember which session this process is using, so a later `-i --continue`
    /// picks it up. Best-effort: an unwritable state directory must not fail a
    /// session.
    fn record_session(&self) {
        if let Some(session_id) = self.session_id() {
            crate::state::remember_interactive_session(&session_id);
        }
    }

    /// The session this turn submits to: the CLI's recorded session id for the
    /// first generation, else the user's `-s` name or this session's own base id.
    ///
    /// It is never `None` — see [`interactive_session_base`]: a session-less
    /// submission lands in the backend's shared DEFAULT session, where unrelated
    /// interactive sessions would inherit each other's context and queue behind
    /// each other.
    fn session_id(&self) -> Option<String> {
        if self.generation == 0 {
            if let Some(id) = &self.initial_session_id {
                return Some(id.clone());
            }
        }
        match &self.session_name {
            Some(name) if self.generation == 0 => Some(name.clone()),
            Some(name) => Some(format!("{name}-{}", self.generation)),
            None if self.generation == 0 => Some(interactive_session_base().to_string()),
            None => Some(format!("{}-{}", interactive_session_base(), self.generation)),
        }
    }

    /// The opening banner: the session and only the knobs this session actually
    /// changed.
    ///
    /// It used to list one fixed sentence, so a session started with `--coding`,
    /// `--access read-build` or a token budget looked exactly like a default one —
    /// the reader had to remember the command line. A banner that lists every
    /// default says nothing, so only deviations appear (format plan P1-8).
    fn banner(&self) {
        if !self.tty || !human_output_enabled(self.quiet) {
            return;
        }
        for line in self.banner_lines() {
            crate::print_stdout_line(&line);
        }
    }

    /// The banner's two lines, pure so the knobs can be tested without a terminal.
    fn banner_lines(&self) -> Vec<String> {
        let session = self.session_id().unwrap_or_else(|| "default".to_string());
        // No engine field: the CLI tool loop is the only engine left, so naming it
        // on every banner would be noise.
        let mut line = format!("Browser4 agent · session={session}");
        if self.resumed {
            // Say it: a continued conversation behaves differently from a fresh one
            // (the model already knows the earlier tasks).
            line.push_str(" · resumed");
        }
        if self.coding {
            line.push_str(" · coding=on");
        }
        if let Some(access) = self.access.as_deref().filter(|access| !access.is_empty()) {
            line.push_str(&format!(" · access={access}"));
        }
        if !self.add_dirs.is_empty() {
            // The folders are long absolute paths, so the banner says how many and
            // names them after the other knobs instead of hiding the grant.
            line.push_str(&format!(" · add-dir={}", self.add_dirs.join(",")));
        }
        if let Some(workspace) = self.workspace.as_deref() {
            // Every task of the session writes there in place: the one knob a long session must
            // not have to remember from the command line it started with.
            line.push_str(&format!(" · workspace={workspace}"));
        }
        if self.unrestricted {
            // A session-wide power grant must never be silent.
            line.push_str(" · unrestricted");
        }
        if let Some(budget) = self.token_budget.filter(|budget| *budget > 0) {
            line.push_str(&format!(" · budget={}", format_token_amount(budget as u64)));
        }
        // LLM overrides only appear when the user actually set one — the banner
        // stays minimal for default sessions (banner_lines has dedicated tests
        // asserting these keys are absent when unset).
        if let Some(provider) = self.provider_override.as_deref() {
            line.push_str(&format!(" · provider={provider}"));
        }
        if let Some(model) = self.model_override.as_deref() {
            line.push_str(&format!(" · model={model}"));
        }
        if let Some(effort) = self.reasoning_effort_override.as_deref() {
            line.push_str(&format!(" · effort={effort}"));
        }
        if self.quiet {
            line.push_str(" · quiet");
        }
        // The web console is the same session over the REST API: the banner is the one
        // place a terminal user can discover it without reading docs, and the session
        // in the query string is what makes "open the page and keep going" work.
        let console_url = format!(
            "{}/agent.html?session={}",
            self.base_url.trim_end_matches('/'),
            urlencoding::encode(&session)
        );
        vec![
            line,
            "  type a task · /help for commands · Ctrl+C cancels the running task".to_string(),
            format!("  web console: {console_url}  ·  same session"),
        ]
    }

    fn prompt(&mut self, console: &Console) {
        if !self.tty || !human_output_enabled(self.quiet) {
            self.prompt_pending = false;
            return;
        }
        // The console owns the prompt line: it draws the prompt and the draft the
        // user is typing (and puts the caret back where it belongs). The prompt
        // text itself says what the line will do.
        self.refresh_prompt();
        console.draw();
        self.prompt_pending = false;
    }

    /// What the next typed line means, as the prompt says it.
    ///
    /// `agent> ` is a task, `steer> ` a message to the running task, `steer[N]> `
    /// how many of those the agent has not seen yet, and `steer!> ` that an access
    /// request is waiting for the operator. The shape is what tells a user whether
    /// typing interrupts the run — it used to be one fixed `agent> `.
    fn prompt_text(&self) -> String {
        if self.current.is_none() {
            return line_editor::PROMPT.to_string();
        }
        if self.current.as_ref().and_then(|f| f.renderer.pending_question()).is_some() {
            return "answer> ".to_string();
        }
        if self.access_pending > 0 {
            return "steer!> ".to_string();
        }
        let queued = self.queued_steers();
        if queued > 0 {
            return format!("steer[{queued}]> ");
        }
        "steer> ".to_string()
    }

    /// Steering lines accepted but not yet seen by the agent.
    fn queued_steers(&self) -> u64 {
        match self.current.as_ref() {
            Some(follower) => self
                .accepted_steers
                .saturating_sub(follower.resolved_steers),
            None => 0,
        }
    }

    /// Point the prompt line at the current state, redrawing it in place when the
    /// session already owns the terminal.
    fn refresh_prompt(&self) {
        if let Some(console) = self.console.as_ref() {
            console.set_prompt(&self.prompt_text());
        }
    }

    /// Start a task with no steers and no access requests observed yet.
    fn reset_task_observations(&mut self) {
        self.accepted_steers = 0;
        self.access_pending = 0;
        self.access_seen.clear();
        self.last_access_poll = None;
    }

    fn out(&self, line: &str) {
        if !human_output_enabled(self.quiet) {
            return;
        }
        crate::print_stdout_line(line);
    }

    /// Run until the user quits (or stdin reaches EOF).
    ///
    /// A line typed while a task is running is a steering message; a line typed
    /// while idle starts a task. Both paths are the interactive counterpart of
    /// the one-shot form, not a different execution path.
    async fn run(mut self, initial_task: Option<String>) -> Result<(), String> {
        // The console owns the prompt line only when this session really draws it:
        // a terminal on BOTH ends, and human output enabled. `--quiet` / `--json`
        // leave stdout to the machine, and a pipe (`-i | tee log`) must not carry
        // prompts or escape codes into the log — the old check looked at stdin
        // alone, so the prompt and the `\r\x1b[J` redraw landed in the file.
        let owns_prompt = prompt_owner(
            self.tty,
            io::stdout().is_terminal(),
            human_output_enabled(self.quiet),
        );
        // cbreak before the reader thread starts, so the first key is decoded. The
        // guard sits on THIS stack frame: `/quit` returns from the session and the
        // process exits without joining the reader thread, so a guard living there
        // was never dropped and the terminal stayed in `-icanon -echo`.
        let raw = if owns_prompt {
            line_editor::RawMode::enable()
        } else {
            None
        };
        let key_editing = raw.is_some();
        let console = line_editor::Console::new(line_editor::PROMPT, owns_prompt, key_editing);
        let _terminal = line_editor::ConsoleGuard::begin(&console, raw);
        self.console = Some(Arc::clone(&console));

        // Pin the session this process uses before anything is submitted: a later
        // `agent run -i --continue` resumes it, and `/new` records its successor.
        self.record_session();
        self.banner();
        if self.resumed {
            let session = self.session_id().unwrap_or_else(|| "default".to_string());
            let age = self.resumed_at.as_deref().and_then(recorded_age);
            match age.filter(|age| age.num_minutes() >= INTERACTIVE_CONTEXT_TTL_MINUTES) {
                // The backend drops an idle session's conversation; saying "resumed"
                // while the context is already gone would be a lie.
                Some(age) => self.out(&format!(
                    "↻ resumed session {session} — last used {}h ago, and the backend keeps a \
                     session's conversation for 12h by default, so it may start empty",
                    age.num_hours()
                )),
                None => self.out(&format!("↻ resumed session {session}")),
            }
        }

        if let Some(task) = initial_task.filter(|task| !task.trim().is_empty()) {
            // A bad initial task (a missing LLM key, a backend hiccup) must not
            // throw the user out of an interactive session they just opened.
            if let Err(error) = self.start_task(task.trim().to_string()).await {
                self.out(&format!("✖ {error}"));
            }
        }

        let mut lines = spawn_stdin_reader(Arc::clone(&console), key_editing);
        let mut ctrl_c = Box::pin(tokio::signal::ctrl_c());
        let mut termination = TerminationSignals::new();
        let mut ticker = tokio::time::interval(EVENT_POLL_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        let mut terminated = false;
        let mut failure: Option<String> = None;
        // A Ctrl+C with nothing to cancel only warns; a second one leaves.
        let mut last_ctrl_c: Option<Instant> = None;
        loop {
            if self.prompt_pending && self.current.is_none() {
                self.prompt(&console);
            }

            tokio::select! {
                input = lines.recv() => {
                    let Some(input) = input else { break };
                    match input {
                        Input::Line(line) => {
                            // A slash command that fails must not throw the user out of
                            // the session without the closing lines: remember it, end the
                            // loop, and return it after the same teardown every other path
                            // gets.
                            match self.handle_line(line).await {
                                Ok(true) => {
                                    // A line the session just acted on is the natural
                                    // moment to say that a running coding task is waiting
                                    // on an access request: the operator typed something,
                                    // so the answer is worth putting on screen now.
                                    self.poll_access_requests().await;
                                }
                                Ok(false) => break,
                                Err(error) => {
                                    failure = Some(error);
                                    break;
                                }
                            }
                        }
                        // Tab: the editor stores the buffer, the session knows the
                        // commands. Answer, then keep reading keys.
                        Input::Complete { line, cursor } => {
                            self.complete_line(&console, &line, cursor);
                        }
                        Input::Interrupt => {
                            if self.interrupt(&console, &mut last_ctrl_c).await {
                                break;
                            }
                        }
                    }
                }
                _ = ticker.tick() => {
                    self.poll_and_recover().await;
                    if let Some(follower) = self.current.as_mut() {
                        follower.emit_heartbeat();
                    }
                    // Access requests a coding task is waiting on: the operator only
                    // finds out because the session says so.
                    self.poll_access_requests().await;
                    self.refresh_prompt();
                }
                _ = ctrl_c.as_mut() => {
                    if self.interrupt(&console, &mut last_ctrl_c).await {
                        break;
                    }
                    ctrl_c = Box::pin(tokio::signal::ctrl_c());
                }
                _ = termination.recv() => {
                    // SIGTERM / SIGHUP: a killed interactive session used to leave the
                    // terminal without echo. The guard restores it on the way out; say
                    // so before the process goes away.
                    terminated = true;
                    self.out("⏹ session terminated by a signal — the terminal is restored");
                    break;
                }
            }
        }

        // `/quit` (or stdin reaching EOF) used to end the session silently even
        // though the task kept running server-side: the next `agent list` showed a
        // `processing` row the user had no explanation for. Say it, and name the
        // commands that still apply once the prompt is gone (format plan P1-7).
        if let Some(follower) = self.current.as_ref() {
            self.out(&format!(
                "⚠ task {} keeps running — agent status {} · agent cancel {}",
                follower.task_id, follower.task_id, follower.task_id
            ));
        }

        self.print_pending_summary_if_any().await;
        // Name the way back: the conversation lives on under this session id for
        // 12h by default, and `--continue` is one flag. A TTY-only line: piped
        // sessions keep their byte-exact output.
        if self.tty {
            if let Some(session_id) = self.session_id() {
                self.out(&format!(
                    "↻ resume this session: agent run -i --continue (or -s {session_id})"
                ));
            }
        }
        self.out("");
        // The session is over: take the prompt line away so the shell's own
        // prompt is not appended to a dangling `agent> `. The guard then restores
        // the terminal settings.
        console.release();
        if let Some(failure) = failure {
            return Err(failure);
        }
        if terminated {
            // Not a clean `/quit`: the caller turns this into a non-zero exit, so a
            // `timeout`/service manager that sent the signal sees a real failure.
            return Err("interactive session terminated by a signal".to_string());
        }
        Ok(())
    }

    /// Handle one input line. Returns `false` when the session should end.
    async fn handle_line(&mut self, line: String) -> Result<bool, String> {
        let line = line.trim().to_string();
        if line.is_empty() {
            self.prompt_pending = true;
            return Ok(true);
        }

        if let Some(command) = line.strip_prefix('/') {
            // A typed command supersedes the suggestions of the previous task.
            self.next_actions.clear();
            return self.handle_slash_command(command).await;
        }

        // A bare number picks a suggested follow-up while the block is on screen.
        // Only while idle: a number typed mid-run is steering text, not a choice.
        if self.current.is_none() {
            if let Some(index) = action_selection(&line, self.next_actions.len()) {
                return self.run_next_action(index).await;
            }
        }
        // Any other input is a task (or steering) and supersedes the block.
        self.next_actions.clear();

        match self.current.as_ref().map(|follower| follower.task_id.clone()) {
            Some(task_id) => {
                self.steer(&task_id, &line).await;
                self.prompt_pending = self.current.is_none();
            }
            None => {
                // A line typed while a task runs is steering — that is the whole
                // contract of this session, not a property of whether the CLI
                // still holds a follower for the task. Ask the backend before
                // submitting: a task that is still running would queue a second
                // one behind it and the agent would never see the instruction
                // (issue #620).
                match self.running_task().await {
                    Some(task_id) => {
                        self.steer(&task_id, &line).await;
                        self.prompt_pending = self.current.is_none();
                    }
                    // Submission is a one-off failure (LLM key, backend error):
                    // report it and stay in the session.
                    None => {
                        if let Err(error) = self.start_task(line).await {
                            self.out(&format!("✖ {error}"));
                            self.prompt_pending = true;
                        }
                    }
                }
            }
        }
        Ok(true)
    }

    /// Run one suggested follow-up and report what it is about to do.
    ///
    /// A suggestion is a REPL command string, so selecting it takes exactly the
    /// path a typed command takes (`/result --json`, `/stats`, `/resume …`, `/new`).
    async fn run_next_action(&mut self, index: usize) -> Result<bool, String> {
        let Some(action) = self.next_actions.get(index).cloned() else {
            return Ok(true);
        };
        self.next_actions.clear();
        self.out(&format!("▸ {}", action.label));
        match action.command.strip_prefix('/') {
            Some(command) => self.handle_slash_command(command).await,
            None => {
                if let Err(error) = self.start_task(action.command.clone()).await {
                    self.out(&format!("✖ {error}"));
                    self.prompt_pending = true;
                }
                Ok(true)
            }
        }
    }

    /// Show the follow-ups worth choosing after a task ended, when a human is at
    /// the prompt.
    ///
    /// Piped stdin gets nothing: a numbered menu a script cannot answer would only
    /// add noise, and a bare `1` must keep meaning "a task called 1".
    fn offer_next(&mut self, outcome: TaskOutcome) {
        self.next_actions.clear();
        if !self.tty || !human_output_enabled(self.quiet) {
            return;
        }
        let actions = next_actions(&outcome);
        if actions.is_empty() {
            return;
        }
        self.out("");
        for line in format_next_actions(&actions) {
            self.out(&line);
        }
        self.next_actions = actions;
    }

    /// Offer the follow-ups of a task that just ended, filling the failure
    /// semantics from [progress] (and the session's budget when the envelope has
    /// none) and the predicted work from the payload digest.
    fn offer_next_after(&mut self, status: &str, progress: Option<&StatusProgress>) {
        let budget = progress
            .and_then(|progress| progress.effective_budget)
            .or_else(|| self.token_budget.map(|budget| budget.max(0) as u64));
        let outcome = TaskOutcome {
            status: status.to_string(),
            error_code: progress.and_then(|progress| progress.error_code.clone()),
            resumable: progress
                .and_then(|progress| progress.resumable)
                .unwrap_or(status == "cancelled"),
            budget,
            task: self.last_task_text.clone(),
            coding: self.last_task_coding,
            digest: self.last_digest.clone(),
        };
        self.offer_next(outcome);
    }

    /// What a finished task's payload says about the work, for the follow-up menu.
    ///
    /// The status envelope carries counters, not the payload: `filesChanged`,
    /// `problems` and the model's `nextSuggestions` only exist on
    /// `command_result`. Asking for it is therefore only worth doing when the menu
    /// will actually be shown — piped stdin and `/quiet` never make the request.
    async fn fetch_digest(&self, task_id: &str) -> crate::agent_result::ResultDigest {
        if !self.tty || !human_output_enabled(self.quiet) {
            return crate::agent_result::ResultDigest::default();
        }
        match get_command_result(&self.client, &self.base_url, task_id).await {
            Ok(body) => crate::agent_result::digest(&body),
            // The menu is a convenience: an unreachable result endpoint must not
            // turn a finished task into an error.
            Err(_) => crate::agent_result::ResultDigest::default(),
        }
    }
    ///
    /// The follower is the normal source of that knowledge, but it must not be
    /// the only one: a session that lost it — a backend hiccup, a task submitted
    /// before the follower was re-armed — would otherwise take the next typed
    /// line as a second task, queue it behind the live one and lose the
    /// instruction (issue #620).
    ///
    /// Only a *positive* answer steers. An unreachable or unparseable status must
    /// never swallow the line: "cannot tell" means "submit", because submitting is
    /// recoverable and silently dropping the user's instruction is not.
    async fn running_task(&mut self) -> Option<String> {
        // A task of a previous `/new` generation belongs to another agent context:
        // the user asked for a fresh start, so a line is a task, not steering.
        if self.last_task_generation != self.generation {
            return None;
        }
        let task_id = self.last_task.clone()?;
        let body = get_command_status(&self.client, &self.base_url, &task_id)
            .await
            .ok()?;
        // Require a real status envelope: `parse_status_progress` falls back to
        // "running" for anything it cannot read, which is the opposite of what this
        // probe needs.
        let value: Value = serde_json::from_str(&body).ok()?;
        if value.get("status").and_then(|v| v.as_str()).is_none()
            && value.get("processState").and_then(|v| v.as_str()).is_none()
        {
            return None;
        }
        let progress = parse_status_progress(&body);
        (!progress.not_found && !progress.done).then_some(task_id)
    }

    /// Resume the live view of [task_id] after the session stopped following it.
    ///
    /// Accepting a steering line proves the task is alive. Without a follower the
    /// next such line would be taken as a new task again, and the user would see
    /// no steps either — so steering re-attaches from the cursor the released
    /// follower stopped at (no replay of a long log).
    fn attach_if_detached(&mut self, task_id: &str) {
        if self.current.is_some() {
            return;
        }
        // `last_task_seq` is the released follower's cursor; it belongs to this
        // task because both the probe and the release that set it come from
        // `last_task`. Guard anyway: resuming at an unrelated cursor would show
        // the wrong steps.
        let after = if self.last_task.as_deref() == Some(task_id) {
            self.last_task_seq
        } else {
            0
        };
        self.current = Some(TaskFollower::at_cursor(
            task_id,
            after,
            false,
            color_enabled(),
            self.quiet,
        ));
        self.sync_view_flags();
        self.out(&format!(
            "… following task {task_id} again — live steps resume"
        ));
        self.refresh_prompt();
    }

    /// Apply this session's live-view switches to the current follower.
    ///
    /// A follower attached after `/verbose`, `/intent` or `/tools` must inherit the
    /// session's choices; otherwise re-attaching silently reverts the view.
    fn sync_view_flags(&mut self) {
        if let Some(follower) = self.current.as_mut() {
            follower.renderer.verbose = self.verbose;
            follower.renderer.show_intent = self.show_intent;
            follower.renderer.show_tool_calls = self.show_tool_calls;
        }
    }

    /// `/followup <text>`: queue a message that is delivered when the task would
    /// finish, continuing the SAME task with it (pi's follow-up queue).
    ///
    /// A line typed bare at the prompt is steering: it interrupts the running step and
    /// the model sees it at its next round. A follow-up is for "one more thing" that
    /// must not disturb the step in flight; it is appended to the conversation at the
    /// stop point and the run continues, so the task id, the workspace and the whole
    /// conversation stay the same. With no task running there is nothing to continue, so
    /// the text is submitted as a normal task.
    async fn follow_up(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            self.out("usage: /followup <text> (delivered when the running task would finish)");
            return;
        }
        let running = match self.current.as_ref().map(|follower| follower.task_id.clone()) {
            Some(task_id) => Some(task_id),
            None => self.running_task().await,
        };
        let Some(task_id) = running else {
            self.out("no task is running — submitting it as a task instead");
            if let Err(error) = self.start_task(text.to_string()).await {
                self.out(&format!("✖ {error}"));
                self.prompt_pending = true;
            }
            return;
        };

        match send_command_input(&self.client, &self.base_url, &task_id, text, "followUp").await {
            Ok(response) if response.is_success() => {
                let parsed: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
                if parsed.get("accepted").and_then(|v| v.as_bool()) == Some(true) {
                    self.out(
                        "↪ follow-up queued — the task continues with it when the current step \
                         finishes (no new task)",
                    );
                    self.attach_if_detached(&task_id);
                } else {
                    let reason = parsed
                        .get("message")
                        .and_then(|v| v.as_str())
                        .unwrap_or("the task is no longer accepting input");
                    self.out(&format!("⚠ not delivered: {reason}"));
                }
            }
            Ok(response) if response.is_missing_endpoint() => self.out(
                "⚠ this backend cannot accept follow-ups; the line was ignored \
                 (upgrade the backend to deliver messages into a running task)",
            ),
            Ok(response) => self.out(&format!(
                "⚠ follow-up failed: HTTP {} {}",
                response.status,
                truncate(response.body.trim(), 200)
            )),
            Err(error) => self.out(&format!("⚠ follow-up failed: {error}")),
        }
    }

    async fn steer(&mut self, task_id: &str, text: &str) {
        match send_command_input(&self.client, &self.base_url, task_id, text, "steer").await {
            Ok(response) if response.is_success() => {
                let parsed: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
                if parsed.get("accepted").and_then(|v| v.as_bool()) == Some(true) {
                    self.accepted_steers = self.accepted_steers.saturating_add(1);
                    self.out("↪ steering queued — the agent sees it at its next model round");
                    self.attach_if_detached(task_id);
                    self.refresh_prompt();
                } else {
                    let reason = parsed
                        .get("message")
                        .and_then(|v| v.as_str())
                        .unwrap_or("the task is no longer accepting input");
                    self.out(&format!("⚠ not delivered: {reason}"));
                }
            }
            Ok(response) if response.is_missing_endpoint() => self.out(
                "⚠ this backend cannot accept steering input; the line was ignored \
                 (upgrade the backend to inject messages into a running task)",
            ),
            Ok(response) => self.out(&format!(
                "⚠ steering failed: HTTP {} {}",
                response.status,
                truncate(response.body.trim(), 200)
            )),
            Err(error) => self.out(&format!("⚠ steering failed: {error}")),
        }
    }

    async fn start_task(&mut self, task: String) -> Result<(), String> {
        // A task is user text too: a pasted line can carry the same terminal
        // escapes as a typed one. Sanitizing here also keeps the label and the
        // tracked title free of control noise.
        let task = sanitize_task_text(&task);
        if task.is_empty() {
            return Ok(());
        }
        self.next_actions.clear();
        // A new task starts from a clean slate: the previous task's evidence must not
        // shape the follow-ups offered after THIS one. (Set only once the task is
        // accepted: a rejected submission must not clobber the previous task's.)
        self.last_digest = crate::agent_result::ResultDigest::default();
        let extra = self.payload();
        let task_id = crate::submit_agent_task(&self.client, &self.base_url, &task, extra).await?;
        // A rewind applies to exactly one submission: the next task continues the
        // conversation from wherever this one ends.
        self.pending_rewind = None;
        // The follow-up menu describes THIS task, so its text and coding flag have
        // to travel with the submission: left at their defaults, a `--coding`
        // session offered browse-shaped follow-ups and a non-resumable failure
        // lost its "try the same task again" entry.
        self.last_task_text = Some(task.clone());
        self.last_task_coding = self.coding;
        // A blank line separates two tasks, and the line names the task: a session
        // that runs several tasks used to be one undifferentiated stream of steps
        // (format plan P1-6). `▶ task <id>` stays as the leading substring.
        self.out("");
        self.out(&format!("▶ task {task_id} — {}", task_label(&task)));
        crate::json_field("task_id", json!(&task_id));
        let _ = crate::state::track_async_task(&task_id, "agent", &task, None);
        self.current = Some(TaskFollower::new(
            &task_id,
            false,
            color_enabled(),
            self.quiet,
        ));
        // A follower created after `/verbose on` starts verbose; `/quiet on`
        // already arrived through the constructor's `quiet` argument.
        self.sync_view_flags();
        if let Some(follower) = self.current.as_mut() {
            follower.renderer.verbose = self.verbose;
        }
        // A new task starts with no steers and no access requests: the prompt says
        // `steer> ` and will move to `steer[N]> ` / `steer!> ` only when something
        // actually happens.
        self.reset_task_observations();
        self.refresh_prompt();
        self.prompt_pending = false;
        // A request that already exists (a resumed task, or one that asked while it
        // was being submitted) is announced before the first page is pulled: that
        // poll may complete the task, and a completed task no longer takes `/approve`.
        self.poll_access_requests().await;
        // Pull the first page now instead of waiting for the next tick: the
        // opening steps show up immediately, and a task that already finished
        // renders its result before the next line of input is read. With piped
        // stdin the session used to exit before it ever polled, dropping the
        // result silently.
        self.poll_and_recover().await;
        Ok(())
    }

    /// The `command_run` payload of this turn, honoring the live `/coding` and
    /// `/noop-limit` knobs.
    ///
    /// The payload carries ONLY arguments the backend's `command.run` declares
    /// (`sessionId` is the documented transport argument); the interactive mode
    /// itself is a CLI-side concept and must not leak into the tool call.
    ///
    /// `unattended` is the one place the REPL decides it: a TTY means a human is
    /// watching this run, so the server-wide `browser4.agent.access` policy
    /// applies; without a TTY nobody can answer an approval, so the backend's
    /// unattended default takes over (see plan P4-1).
    fn payload(&self) -> Value {
        let mut payload = self.payload_with(self.token_budget);
        // `/rewind <task-id>`: the NEXT task continues the session's conversation from
        // where that task began (the abandoned branch is summarized by the backend).
        // Set only for this submission; `start_task` clears it once the task is accepted,
        // so a second task is not silently rewound again.
        if let Some(task_id) = self.pending_rewind.as_deref().map(str::trim).filter(|id| !id.is_empty()) {
            payload["rewindTaskId"] = json!(task_id);
        }
        payload
    }

    /// [`Self::payload`] with an explicit token budget, so `/resume --budget N`
    /// can continue one task under a larger cap without changing the session's.
    fn payload_with(&self, token_budget: Option<i64>) -> Value {
        let mut extra = crate::build_agent_run_extra(
            &self.engine,
            self.noop_limit,
            self.coding,
            self.fresh_workspace,
            self.shared_workspace,
            self.access.as_deref(),
            Some(!self.tty),
            self.session_id().as_deref(),
            token_budget,
        );
        // Extra folders granted with `--add-dir`: every task of this session keeps
        // the grant, exactly like `--access` does. The list is already absolute.
        crate::apply_add_dirs(&mut extra, &self.add_dirs);
        // `--workspace <dir>` is session-wide in `-i` mode, exactly like `--add-dir`: every task
        // this REPL submits runs in that directory, in place. Already absolute.
        crate::apply_workspace_override(&mut extra, self.workspace.as_deref());
        // `--unrestricted` is a session-wide grant, exactly like `--add-dir`: every
        // task this REPL submits carries it until `-i` exits.
        crate::apply_unrestricted(&mut extra, self.unrestricted);
        // `/intent on|off` reaches the backend, not just the renderer: the line is only
        // produced because the system prompt asks for it, so toggling it locally without
        // telling the backend would either keep paying tokens for a hidden line or render
        // nothing. An explicit toggle is sent verbatim (`on` must override a server
        // default of off); an untouched switch sends nothing and leaves the server
        // default (`browser4.agent.intent.enabled`) as the single source of truth.
        if let Some(value) = self.intent_override {
            extra["intent"] = json!(value);
        }
        // Session-wide LLM overrides (provider/model/reasoningEffort).
        // Omitted values keep the backend's defaults — blank strings never reach here
        // (new() and the setter normalize them to None).
        if let Some(name) = self.provider_override.as_deref() {
            extra["providerName"] = json!(name);
        }
        if let Some(name) = self.model_override.as_deref() {
            extra["modelName"] = json!(name);
        }
        if let Some(effort) = self.reasoning_effort_override.as_deref() {
            extra["reasoningEffort"] = json!(effort);
        }
        extra
    }

    /// `/rewind [<task-id>|off]`: make the NEXT task continue the session's conversation
    /// from the point where that task began (pi's navigateTree).
    ///
    /// The backend installs that conversation checkpoint, summarizes the branch the
    /// session leaves, and runs the next task from there — so "that approach did not
    /// work, go back and try this instead" does not need a new session (and does not
    /// lose what the abandoned branch learned). With no argument it reports the armed
    /// rewind; `off` cancels it.
    fn set_rewind(&mut self, argument: &str) {
        let argument = argument.trim();
        match argument {
            "" => match self.pending_rewind.as_deref() {
                Some(task_id) => self.out(&format!(
                    "rewind armed: the next task continues the conversation from before {task_id} \
                     (/rewind off cancels)"
                )),
                None => self.out(
                    "usage: /rewind <task-id> — the next task continues the conversation from where \
                     that task began (the abandoned branch is summarized); /rewind off cancels",
                ),
            },
            "off" | "none" | "cancel" => {
                if self.pending_rewind.take().is_some() {
                    self.out("rewind cancelled — the next task continues the current conversation");
                } else {
                    self.out("no rewind was armed");
                }
            }
            task_id => {
                self.pending_rewind = Some(task_id.to_string());
                self.out(&format!(
                    "rewind armed: the next task continues the conversation from before task {task_id}"
                ));
                self.out("  (the branch this session leaves is summarized and carried along)");
            }
        }
    }

    /// `/resume [--budget <tokens>] [task-id]`: continue the last (or named) task
    /// with the workspace and files the interrupted run already produced.
    async fn resume_command(&mut self, argument: &str) {        let (task_id, budget) = match parse_resume_args(argument) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.out(&format!("✖ {error}"));
                return;
            }
        };
        let Some(task_id) = task_id.or_else(|| self.last_task.clone()) else {
            self.out("no task to resume — type a task first, or /resume <task-id>");
            return;
        };
        self.resume_task(&task_id, budget).await;
    }

    /// Submit a backend-side resume of [resume_id] and follow the new task.
    ///
    /// The task text is empty on purpose: the checkpoint's instruction is the
    /// base, and the CLI cannot invent it. `token_budget` overrides the session's
    /// `--token-budget` for this run only — a "continue" after a budget abort is
    /// meaningless under the same exhausted cap.
    async fn resume_task(&mut self, resume_id: &str, token_budget: Option<i64>) {
        let extra = self.resume_payload(resume_id, token_budget);
        match crate::submit_agent_task(&self.client, &self.base_url, "", extra).await {
            Ok(task_id) => {
                self.next_actions.clear();
                // A resume is a new task too: the follow-up evidence starts over, and
                // the predictions describe the continued work, not the old task.
                self.last_digest = crate::agent_result::ResultDigest::default();
                self.last_task_text = Some(format!("resume {resume_id}"));
                self.last_task_coding = self.coding;
                self.out("");
                self.out(&format!("▶ resume {resume_id} → task {task_id}"));
                crate::json_field("task_id", json!(&task_id));
                let _ = crate::state::track_async_task(
                    &task_id,
                    "agent",
                    &format!("resume {resume_id}"),
                    None,
                );
                self.current = Some(TaskFollower::new(
                    &task_id,
                    false,
                    color_enabled(),
                    self.quiet,
                ));
                self.sync_view_flags();
                self.prompt_pending = false;
                self.poll_and_recover().await;
            }
            Err(error) => {
                self.out(&format!("✖ {error}"));
                self.prompt_pending = true;
            }
        }
    }

    /// The `command_run` payload of a resume: the session's knobs, the chosen
    /// budget, and the checkpoint id.
    fn resume_payload(&self, resume_id: &str, token_budget: Option<i64>) -> Value {
        let mut extra = self.payload_with(token_budget.or(self.token_budget));
        crate::apply_resume_task_id(&mut extra, Some(resume_id));
        extra
    }

    async fn poll_current(&mut self) -> Result<(), String> {
        let Some(follower) = self.current.as_mut() else {
            return Ok(());
        };
        match follower.poll(&self.client, &self.base_url).await? {
            PollOutcome::Running => Ok(()),
            PollOutcome::Done { status } => self.complete_current(status).await,
        }
    }

    /// Poll the live follower, and keep it alive when the poll fails.
    ///
    /// The follower gives up on a whole failure window (transport failures, an
    /// unknown task id, …): report it instead of going silent, then decide
    /// whether the task is still worth following ([`Self::recover_current`]).
    async fn poll_and_recover(&mut self) {
        if self.current.is_none() {
            return;
        }
        if let Err(error) = self.poll_current().await {
            self.out(&format!("⚠ {error}"));
            self.recover_current().await;
        }
    }

    /// Decide what happens to a task whose follower just gave up.
    ///
    /// `agent run -i` used to drop the follower on any error, which is why an
    /// error mid-run ended the step-by-step output while the task kept running
    /// ([issue #620](https://github.com/platonai/Browser4/issues/620)): `/status`
    /// went on reporting new steps, but nothing was printing them. The follower
    /// is therefore abandoned only when the backend says the task is gone or
    /// finished; a task that is still running — or a backend that still cannot
    /// answer — keeps being followed, with a fresh outage window.
    async fn recover_current(&mut self) {
        let Some(follower) = self.current.as_ref() else {
            // The error came from completing the task (`complete_current` took
            // the follower already): there is nothing left to follow.
            self.prompt_pending = true;
            return;
        };
        let task_id = follower.task_id.clone();

        let progress = get_command_status(&self.client, &self.base_url, &task_id)
            .await
            .ok()
            .map(|body| parse_status_progress(&body));

        if let Some(progress) = &progress {
            if progress.not_found {
                if let Some(follower) = self.current.take() {
                    self.release_current(follower, "unknown", false);
                }
                self.prompt_pending = true;
                return;
            }
            if progress.done {
                let status = progress.word.clone();
                if let Err(error) = self.complete_current(status).await {
                    self.out(&format!("⚠ {error}"));
                }
                return;
            }
        }

        // Still running — or the backend is unreachable, which is exactly the
        // case the follower's window was re-armed for. Keep the live view.
        let resumed = self.current.as_mut().map(TaskFollower::resume).is_some();
        if resumed {
            self.out("… still following it; the live step view resumes when the backend answers");
        }
        self.prompt_pending = false;
    }

    /// Remember a task whose follower is going away: its id, its cursor, and the
    /// steps this session counted itself.
    ///
    /// The saved tally is what `/stats` answers with when the backend serves no
    /// counters for the task — without it, a finished task's numbers died with
    /// its follower.
    fn release_current(&mut self, follower: TaskFollower, status: &str, is_done: bool) {
        let elapsed_ms = follower.elapsed().as_millis() as u64;
        let observed = follower.observed.clone();
        let steps = observed.events;
        let task_id = follower.task_id.clone();
        self.last_task = Some(task_id.clone());
        self.last_task_generation = self.generation;
        self.last_task_seq = follower.after;
        self.last_local_stats = Some(TaskStatsReport {
            task_id: task_id.clone(),
            status: status.to_string(),
            is_done,
            elapsed_ms: Some(elapsed_ms),
            stats: observed,
            local: true,
            // A locally tallied report never saw the backend's gauges.
            mutations: None,
            read_only_rounds: None,
        });
        // `-i --json` used to overwrite `task_id`/`raw`/`stats` on every task, so a
        // harness that ran two tasks could only see the last one. The scalars stay
        // (they are documented as "the last task"); `tasks` accumulates the whole
        // session in order (format plan P0-5).
        self.tasks_json.push(json!({
            "taskId": task_id,
            "status": status,
            "isDone": is_done,
            "elapsedMs": elapsed_ms,
            "steps": steps,
            // The text is what a person recognizes: `/tasks` names the task, not
            // just its id, and the id alone is unusable a few tasks in.
            "task": self
                .last_task_text
                .as_deref()
                .map(task_label)
                .unwrap_or_default(),
        }));
        crate::json_field("tasks", json!(&self.tasks_json));
        // Nothing is running any more: the prompt goes back to `agent> ` and the
        // pending-request count belongs to the finished task.
        self.access_pending = 0;
        self.refresh_prompt();
    }

    async fn complete_current(&mut self, status: String) -> Result<(), String> {
        let Some(follower) = self.current.take() else {
            return Ok(());
        };
        let task_id = follower.task_id.clone();
        let elapsed = follower.elapsed();
        let skipped = follower.skipped_steps;
        let tool_calls = follower.observed.tool_calls;
        self.release_current(follower, &status, true);
        self.prompt_pending = true;

        match status.as_str() {
            "done" => {
                let result = get_command_result(&self.client, &self.base_url, &task_id).await?;
                let cost = terminal_cost_chain(&self.client, &self.base_url, &task_id).await;
                self.out(&terminal_status_line(
                    TerminalStatus::Completed,
                    elapsed,
                    &task_id,
                    &cost,
                    None,
                ));
                self.print_payload(&task_id, &result, crate::pretty_active());
                crate::json_field("raw", crate::json_text_or_value(&result));
                let _ = crate::state::update_async_task_status(&task_id, "completed", None);
                // The payload is already here: read the follow-up evidence out of it
                // instead of asking the backend a second time.
                self.last_digest = crate::agent_result::digest(&result);
                self.offer_next_after("done", None);
            }
            "cancelled" => {
                let suffix = if tool_calls > 0 {
                    format!("{tool_calls} tool(s)")
                } else {
                    String::new()
                };
                self.out(&terminal_status_line(
                    TerminalStatus::Cancelled,
                    elapsed,
                    &task_id,
                    &suffix,
                    None,
                ));
                let _ = crate::state::update_async_task_status(&task_id, "cancelled", None);
                // The envelope still knows the budget and the resume flag; ask it
                // instead of guessing from the session's `--token-budget`.
                self.last_digest = self.fetch_digest(&task_id).await;
                let progress = status_failure_progress(&self.client, &self.base_url, &task_id).await;
                self.offer_next_after("cancelled", progress.as_ref());
            }
            _ => {
                self.last_digest = self.fetch_digest(&task_id).await;
                let progress = status_failure_progress(&self.client, &self.base_url, &task_id).await;
                let detail = failure_detail(progress.as_ref())
                    .unwrap_or_else(|| "the task reported failure".to_string());
                self.out(&terminal_status_line(
                    TerminalStatus::Failed,
                    elapsed,
                    &task_id,
                    "",
                    Some(&detail),
                ));
                if let Some(hint) = resume_hint_line(&task_id, progress.as_ref()) {
                    self.out(&hint);
                }
                let _ = crate::state::update_async_task_status(&task_id, "failed", None);
                self.offer_next_after("failed", progress.as_ref());
            }
        }

        // An unreadable step is skipped so the live view survives it; say so once
        // at the end rather than letting the count vanish with the follower.
        if skipped > 0 {
            self.out(&format!(
                "⚠ {skipped} step(s) could not be displayed and were skipped"
            ));
        }

        // A finished task may still hold requests nobody answered: name them while
        // the session can still take `/approve`.
        if self.access_may_be_requested() || !self.access_seen.is_empty() {
            self.report_pending_access(&task_id, true).await;
        }

        Ok(())
    }

    async fn handle_slash_command(&mut self, command: &str) -> Result<bool, String> {
        let mut parts = command.splitn(2, char::is_whitespace);
        let name = parts.next().unwrap_or_default();
        let argument = parts.next().unwrap_or_default().trim();

        match name {
            "quit" | "exit" | "q" => return Ok(false),
            "help" | "h" | "?" => self.print_help_or_command(argument),
            "status" => self.print_status().await,
            "tasks" => self.print_tasks(argument),
            "result" => self.print_result(argument).await,
            "cancel" | "stop" => self.cancel_current().await,
            // `/resume [--budget <tokens>] [task-id]`: continue an interrupted
            // (or budget-aborted) task with its workspace and files.
            "resume" => self.resume_command(argument).await,
            // `/rewind <task-id>`: arm the next task to continue the conversation from
            // that task's start; the abandoned branch is summarized.
            "rewind" => self.set_rewind(argument),
            "new" => self.new_session(),
            "coding" => self.set_coding(argument),
            "add-dir" => self.add_dir(argument),
            "dirs" => self.print_dirs(argument),
            // `/followup <text>`: delivered when the task would stop; it continues the
            // SAME task instead of interrupting it (bare text is steering).
            "followup" | "follow-up" => self.follow_up(argument).await,
            "quiet" => self.set_quiet(argument),
            "verbose" => self.set_verbose(argument),
            // `/intent [on|off]`: the model's one-line "what happens next, and why".
            // `/tools [on|off]`: the tool call/result lines themselves.
            "intent" => self.set_intent(argument),
            "tools" => self.set_tool_calls(argument),
            "noop-limit" => self.set_noop_limit(argument),
            // LLM overrides — session-wide, every task inherits.
            // `/provider <name>` sets; `/provider off` or blank resets to default.
            "provider" => self.set_provider(argument),
            "model" => self.set_model(argument),
            "effort" => self.set_effort(argument),
            // `/llm` (no args): show current provider/model/effort overrides.
            "llm" => self.show_llm_overrides(),
            "session" => {
                let session = self.session_id().unwrap_or_else(|| "default".to_string());
                self.out(&format!("session: {session}"));
            }
            "events" => self.print_events(argument).await,
            // `/stats [task-id]`: no argument means the running (or last) task.
            "stats" => self.print_stats(argument).await,
            // `/goal [--json] [--task <id>]` reads it; `/goal <text>` replaces it. The one
            // channel that may move a running task's goal — no tool the model can call
            // rewrites it, which is what makes "the run does not drift" an engine property.
            "goal" => self.goal_command(argument).await,
            // `/answer <text>`: resume the `system.askUser` question the run is blocked on.
            // A plain line stays steering; an answer has to reach the waiting tool, not the
            // next model round.
            "answer" => self.answer_question(argument).await,
            // `/history [n]` / `/history clear`: the tasks earlier sessions ran.
            "history" => self.print_history(argument),
            // The access-approval commands are answered by the session itself,
            // straight against the agent-access REST endpoints — the model never
            // sees them.
            "access" => self.print_access(argument).await,
            "approve" => self.decide_access(argument, "approve").await,
            "deny" => self.decide_access(argument, "deny").await,
            other => match suggest_command(other) {
                Some(suggestion) => self.out(&format!(
                    "unknown command /{other} — did you mean /{suggestion}? (/help lists them)"
                )),
                None => self.out(&format!(
                    "unknown command /{other} — type /help for the list"
                )),
            },
        }
        self.prompt_pending = self.current.is_none();
        Ok(true)
    }

    /// The task an access command applies to: the explicit argument, else the
    /// running (or last) task of this session.
    fn access_task_id(&self, argument: &str) -> Option<String> {
        match argument.trim() {
            "" => self
                .current
                .as_ref()
                .map(|follower| follower.task_id.clone())
                .or_else(|| self.last_task.clone()),
            named => Some(named.to_string()),
        }
    }

    /// `/answer <text>`: deliver the answer the running task is waiting for.
    ///
    /// It has to go through `POST /api/commands/{id}/answer`: the agent is blocked inside
    /// `system.askUser`, and a steer would queue behind that block instead of resuming it.
    /// The question id comes from the live `question.asked` step, so an answer typed after
    /// the question changed is refused rather than delivered to the wrong one.
    async fn answer_question(&mut self, argument: &str) {
        let text = argument.trim();
        if text.is_empty() {
            self.out("usage: /answer <text>");
            return;
        }
        let Some(task_id) = self.access_task_id("") else {
            self.out("no task in this session yet — pass the task id explicitly: agent answer <id> <text>");
            return;
        };
        let question_id = self
            .current
            .as_ref()
            .and_then(|follower| follower.renderer.pending_question())
            .map(str::to_string);
        let Some(question_id) = question_id else {
            self.out(
                "no question is pending in this session — `agent status <id>` shows `pendingQuestion` when one is",
            );
            return;
        };

        match post_command_answer(&self.client, &self.base_url, &task_id, text, Some(&question_id)).await {
            Ok(response) if response.is_success() => {
                let parsed: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
                if parsed
                    .get("answered")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                {
                    self.out(&format!("✔ answer delivered to {task_id} ({question_id})"));
                } else {
                    let reason = parsed
                        .get("reason")
                        .and_then(|v| v.as_str())
                        .unwrap_or("not answered");
                    self.out(&format!("⚠ answer not delivered: {reason}"));
                }
            }
            Ok(response) => {
                let parsed: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
                let reason = parsed
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .unwrap_or_else(|| response.body.trim());
                self.out(&format!(
                    "⚠ answer not delivered (HTTP {}): {reason}",
                    response.status
                ));
            }
            Err(error) => self.out(&format!("⚠ could not send the answer: {error}")),
        }
    }

    /// `/access [task-id]`: the task's pending access requests and the operator
    /// grants already active on it (`GET /api/agent/{id}/access`).
    async fn print_access(&mut self, argument: &str) {
        let Some(task_id) = self.access_task_id(argument) else {
            self.out("no task in this session yet; pass the task id explicitly: /access <task-id>");
            return;
        };

        match get_agent_access_view(&self.client, &self.base_url, &task_id).await {
            Ok(response) if response.is_success() => {
                let view: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
                self.render_access_view(&task_id, &view);
            }
            Ok(response) if response.status == 404 => self.out(&format!(
                "no live task '{task_id}' on this server (finished, or belongs to another process)"
            )),
            Ok(response) => self.out(&format!(
                "could not read access view of {task_id}: HTTP {} {}",
                response.status,
                truncate(response.body.trim(), 200)
            )),
            Err(error) => self.out(&format!("could not read access view of {task_id}: {error}")),
        }
    }

    fn render_access_view(&self, task_id: &str, view: &Value) {
        let state = view.get("state").and_then(|v| v.as_str()).unwrap_or("idle");
        self.out(&format!("task {task_id}: state={state}"));

        let pending = view.get("pending").and_then(|v| v.as_array());
        let grants = view.get("grants").and_then(|v| v.as_array());
        let no_pending = pending.map(|p| p.is_empty()).unwrap_or(true);
        let no_grants = grants.map(|g| g.is_empty()).unwrap_or(true);
        if no_pending && no_grants {
            self.out("  (no pending requests, no active grants)");
            return;
        }

        self.out("pending:");
        if let Some(pending) = pending {
            for request in pending {
                let request_id = string_field(request, "requestId").unwrap_or_default();
                let effect = string_field(request, "effect").unwrap_or_default();
                let target = string_field(request, "target").unwrap_or_default();
                // `string_field` already filters empty strings, so `Some` here
                // always means a reason worth printing.
                match string_field(request, "reason") {
                    Some(reason) => {
                        self.out(&format!("  {request_id}  {effect}  {target}  {reason}"))
                    }
                    None => self.out(&format!("  {request_id}  {effect}  {target}")),
                }
            }
        }

        self.out("grants:");
        if let Some(grants) = grants {
            for grant in grants {
                let id = string_field(grant, "id").unwrap_or_default();
                let effects = grant
                    .get("effects")
                    .and_then(|v| v.as_array())
                    .map(|effects| {
                        effects
                            .iter()
                            .filter_map(|e| e.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                let expires_at = string_field(grant, "expiresAt").unwrap_or_default();
                self.out(&format!("  {id}  [{effects}]  expires {expires_at}"));
            }
        }
    }

    /// `/approve` / `/deny <request-id> [task-id]`: the operator's decision on a
    /// pending access request.
    ///
    /// The server answers a guardrail refusal — and every successful deny —
    /// with 409 and the same decision body (a quirk of `decision()` in
    /// AgentAccessController), so 2xx and 409 are both decision responses here,
    /// not errors.
    async fn decide_access(&mut self, argument: &str, action: &str) {
        let mut parts = argument.splitn(2, char::is_whitespace);
        let request_id = parts.next().unwrap_or_default().trim();
        if request_id.is_empty() {
            self.out(&format!("usage: /{action} <request-id> [task-id]"));
            return;
        }
        let task_argument = parts.next().unwrap_or_default();
        let Some(task_id) = self.access_task_id(task_argument) else {
            self.out(&format!(
                "no task in this session yet; pass the task id explicitly: /{action} {request_id} <task-id>"
            ));
            return;
        };

        match post_agent_access_decision(&self.client, &self.base_url, &task_id, request_id, action)
            .await
        {
            Ok(response) if response.is_success() || response.status == 409 => {
                let decision: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
                let id = decision
                    .get("requestId")
                    .and_then(|v| v.as_str())
                    .unwrap_or(request_id);
                let state = string_field(&decision, "state").unwrap_or_default();
                let effect = string_field(&decision, "effect").unwrap_or_default();
                let target = string_field(&decision, "target").unwrap_or_default();
                let expires_at = string_field(&decision, "expiresAt").unwrap_or_default();
                self.out(&format!(
                    "{id}: {state} (effect={effect} target={target} expires={expires_at})"
                ));
            }
            Ok(response) if response.status == 404 => self.out("unknown task or request id"),
            Ok(response) => self.out(&format!(
                "⚠ /{action} failed: HTTP {} {}",
                response.status,
                truncate(response.body.trim(), 200)
            )),
            Err(error) => self.out(&format!("⚠ /{action} failed: {error}")),
        }
    }

    /// Once the session ends, list the access requests still pending so the log
    /// shows what the run was (or would have been) waiting on. Any failure — no
    /// task, an unreachable backend, a 404 — stays silent.
    ///
    /// This used to run for a non-TTY session only, on the theory that a terminal
    /// could ask at any time; in practice the one person who can approve was the
    /// one never told.
    async fn print_pending_summary_if_any(&mut self) {
        let Some(task_id) = self
            .current
            .as_ref()
            .map(|follower| follower.task_id.clone())
            .or_else(|| self.last_task.clone())
        else {
            return;
        };
        self.report_pending_access(&task_id, false).await;
    }

    /// Announce the access requests a task still has pending.
    ///
    /// `session_alive` picks the hint: a live session can answer with
    /// `/approve <id>`, one that is leaving can only name the REST call.
    async fn report_pending_access(&mut self, task_id: &str, session_alive: bool) {
        let Ok(response) = get_agent_access_view_with_timeout(
            &self.client,
            &self.base_url,
            task_id,
            ACCESS_POLL_TIMEOUT,
        )
        .await
        else {
            return;
        };
        if !response.is_success() {
            return;
        }
        let Ok(view) = serde_json::from_str::<Value>(&response.body) else {
            return;
        };
        for line in pending_access_lines(task_id, &view, session_alive) {
            self.out(&line);
        }
    }

    /// Announce access requests a running task is waiting on (`steer!> `).
    ///
    /// The agent asks for a grant and keeps going, so nothing else tells the
    /// operator a request exists — until now only `/access` did, and a coding run
    /// could log "pending" with no prompt saying so. Throttled, limited to tasks
    /// that can produce a request, and silent on any failure: a display
    /// convenience must never disturb the run.
    async fn poll_access_requests(&mut self) {
        let Some(task_id) = self
            .current
            .as_ref()
            .map(|follower| follower.task_id.clone())
        else {
            self.access_pending = 0;
            return;
        };
        if !self.access_may_be_requested() {
            return;
        }
        let now = Instant::now();
        if self
            .last_access_poll
            .map(|at| now.duration_since(at) < ACCESS_POLL_INTERVAL)
            .unwrap_or(false)
        {
            return;
        }
        self.last_access_poll = Some(now);

        let Ok(response) = get_agent_access_view_with_timeout(
            &self.client,
            &self.base_url,
            &task_id,
            ACCESS_POLL_TIMEOUT,
        )
        .await
        else {
            return;
        };
        if !response.is_success() {
            return;
        }
        let Ok(view) = serde_json::from_str::<Value>(&response.body) else {
            return;
        };
        let pending = view
            .get("pending")
            .and_then(|value| value.as_array())
            .cloned()
            .unwrap_or_default();
        self.access_pending = pending.len();
        for request in &pending {
            let request_id = string_field(request, "requestId").unwrap_or_default();
            // One line per request, ever: a poll every 2.5s must not repaint the
            // same announcement.
            if request_id.is_empty() || !self.access_seen.insert(request_id.clone()) {
                continue;
            }
            let effect = string_field(request, "effect").unwrap_or_default();
            let target = string_field(request, "target").unwrap_or_default();
            let hint = format!("/approve {request_id} · /deny {request_id}");
            self.out(&format!(
                "⚠ access request {request_id} · {effect} {target} — {hint}"
            ));
        }
        self.refresh_prompt();
    }

    /// Whether this task can produce an access request at all.
    ///
    /// Only the coding tools ask (`coding.requestAccess`), so a plain browsing
    /// session does not poll: every 2.5 s is cheap, but asking about a task that
    /// cannot request anything is noise.
    fn access_may_be_requested(&self) -> bool {
        self.coding || self.access.is_some()
    }

    fn print_help(&self) {
        self.out("Commands — /help <command> describes one:");
        for group in HELP_GROUPS {
            self.out(&format!("  {group}:"));
            for (name, _, description) in SESSION_HELP.iter().filter(|(_, kind, _)| kind == group) {
                self.out(&format!("    /{name:<12} {description}"));
            }
        }
        self.out("");
        self.out("Anything else is a task. While a task runs, a typed line steers it at its");
        self.out("next model round — /cancel the running task first to start a different one.");
        self.out("After a task ends, type 1–3 to pick a suggested next step.");
        self.out("");
        self.out("Editing: ←/→ Home/End · Ctrl+A/E ends · Ctrl+U/K/W delete · Alt+←/→ by word");
        self.out("         Tab completes commands/ids/folders · ↑/↓ history · Ctrl+L clears");
        self.out("         Ctrl+C clears the line (twice: leave) · Ctrl+D leaves · paste = 1 task");
    }

    /// `/help` (list) and `/help <command>` (one command, plus a suggestion when
    /// the name is a typo).
    fn print_help_or_command(&self, argument: &str) {
        let name = argument.trim().trim_start_matches('/');
        if name.is_empty() {
            self.print_help();
            return;
        }
        if let Some((command, _, description)) = SESSION_HELP
            .iter()
            .find(|(command, _, _)| *command == name)
        {
            self.out(&format!("/{command} — {description}"));
            return;
        }
        match suggest_command(name) {
            Some(suggestion) => self.out(&format!(
                "no /{name} — did you mean /{suggestion}? (/help lists every command)"
            )),
            None => self.out(&format!("no /{name} — /help lists every command")),
        }
    }

    async fn print_status(&mut self) {
        let task_id = self
            .current
            .as_ref()
            .map(|follower| follower.task_id.clone())
            .or_else(|| self.last_task.clone());
        let Some(task_id) = task_id else {
            self.out("no task yet — type a task to start one");
            return;
        };
        // The live follower knows the elapsed time and the step in flight; the
        // status endpoint answers how far the run has got. Together they answer
        // "is it moving", which one of them alone cannot.
        let live = self
            .current
            .as_ref()
            .filter(|follower| follower.task_id == task_id)
            .map(|follower| {
                (
                    follower.elapsed(),
                    follower
                        .last_step
                        .clone()
                        .map(|step| (step, follower.last_step_at.elapsed())),
                )
            });

        match get_command_status(&self.client, &self.base_url, &task_id).await {
            Ok(body) => {
                let progress = parse_status_progress(&body);
                let (elapsed, last_step) = match &live {
                    Some((elapsed, step)) => (
                        Some(*elapsed),
                        step.as_ref().map(|(step, silent)| (step.as_str(), *silent)),
                    ),
                    None => (None, None),
                };
                self.out(&status_line(&task_id, &progress, elapsed, last_step));
            }
            Err(error) => self.out(&format!("could not read status of {task_id}: {error}")),
        }
    }

    /// `/tasks [n]`: the tasks this session ran, newest first.
    ///
    /// `/result`, `/resume` and `/rewind` all take a task id, and until now nothing
    /// in the session printed one: after a few tasks the earlier ones were only
    /// reachable by leaving the session for `agent list`.
    fn print_tasks(&mut self, argument: &str) {
        let count = match argument.trim() {
            "" => 10,
            value => match value.parse::<usize>() {
                Ok(count) if count > 0 => count,
                _ => {
                    self.out(&format!("usage: /tasks [n] (got '{value}')"));
                    return;
                }
            },
        };

        let rows = self.task_rows();
        if rows.is_empty() {
            self.out("no task yet — type a task to start one");
            return;
        }
        let total = rows.len();
        self.out(&format!("tasks ({total}, newest first):"));
        for (task_id, status, duration, label) in rows.iter().take(count) {
            let label = one_line(label);
            if label.is_empty() {
                self.out(&format!("  {task_id}  {status:<9} {duration:>7}"));
            } else {
                self.out(&format!("  {task_id}  {status:<9} {duration:>7}  {label}"));
            }
        }
        self.out("  /result <task-id> · /resume <task-id> · /rewind <task-id>");
    }

    /// The session's tasks, newest first: `(id, status, duration, task text)`.
    ///
    /// The running task comes from the follower (it is not released yet), the rest
    /// from the session's own record — the same list `-i --json` exports.
    fn task_rows(&self) -> Vec<(String, String, String, String)> {
        let mut rows: Vec<(String, String, String, String)> = Vec::new();
        if let Some(follower) = self.current.as_ref() {
            rows.push((
                follower.task_id.clone(),
                "running".to_string(),
                format_run_duration(follower.elapsed().as_millis() as u64),
                self.last_task_text.clone().unwrap_or_default(),
            ));
        }
        for value in self.tasks_json.iter().rev() {
            let task_id = value
                .get("taskId")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            if task_id.is_empty() || rows.iter().any(|(known, ..)| known == task_id) {
                continue;
            }
            rows.push((
                task_id.to_string(),
                value
                    .get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown")
                    .to_string(),
                value
                    .get("elapsedMs")
                    .and_then(|v| v.as_u64())
                    .map(format_run_duration)
                    .unwrap_or_default(),
                value
                    .get("task")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
            ));
        }
        rows
    }

    /// `/stats [task-id]`: what this run cost — LLM rounds and requests, tokens,
    /// tool calls.
    ///
    /// The numbers are the backend's: its counters keep counting steps that have
    /// already fallen out of the bounded event log, which a client-side tally
    /// cannot. Against a backend with no stats endpoint the session falls back to
    /// what it observed itself and labels the report as such.
    async fn print_stats(&mut self, argument: &str) {
        let task_id = match argument.trim() {
            "" => self
                .current
                .as_ref()
                .map(|follower| follower.task_id.clone())
                .or_else(|| self.last_task.clone()),
            named => Some(named.to_string()),
        };
        let Some(task_id) = task_id else {
            self.out("no task yet — type a task to start one");
            return;
        };

        match get_command_stats(&self.client, &self.base_url, &task_id).await {
            Ok(response) if response.is_success() => match parse_task_stats(&response.body) {
                Ok(report) => self.render_stats(report),
                Err(error) => self.out(&format!("could not read stats of {task_id}: {error}")),
            },
            // 404/405/501: an older backend (no stats endpoint) or a run log that
            // expired. Both leave this session's own tally as the only number.
            Ok(response) if response.is_missing_endpoint() => self.print_local_stats(&task_id),
            Ok(response) => self.out(&format!(
                "could not read stats of {task_id}: HTTP {} {}",
                response.status,
                truncate(response.body.trim(), 200)
            )),
            Err(error) => self.out(&format!("could not read stats of {task_id}: {error}")),
        }
    }

    /// `/goal [--json] [--task <id>]` reads a task's goal; `/goal <text>` replaces it.
    ///
    /// Every task runs under a goal the engine pins into every model request, so this is
    /// the answer to "is this run still working on what it was asked to" that a step log
    /// cannot give: the target itself, the plan the run committed to, and which steps it
    /// still owes. Supplying text is the operator's only way to move that target — no tool
    /// the model can call reaches the same queue, which is what "a task never drifts from
    /// its goal" means in practice.
    async fn goal_command(&mut self, argument: &str) {
        let mut rest = argument.trim();
        let mut as_json = false;
        let mut named_task: Option<String> = None;
        loop {
            if let Some(tail) = rest.strip_prefix("--json") {
                as_json = true;
                rest = tail.trim_start();
                continue;
            }
            if let Some(tail) = rest
                .strip_prefix("--task")
                .or_else(|| rest.strip_prefix("-t"))
            {
                let mut parts = tail.trim_start().splitn(2, char::is_whitespace);
                named_task = parts.next().map(str::to_string).filter(|id| !id.is_empty());
                rest = parts.next().unwrap_or_default().trim_start();
                continue;
            }
            break;
        }

        let task_id = match named_task {
            Some(id) => Some(id),
            None => self
                .current
                .as_ref()
                .map(|follower| follower.task_id.clone())
                .or_else(|| self.last_task.clone()),
        };
        let Some(task_id) = task_id else {
            self.out(
                "no task in this session yet — a task's instruction IS its goal; type a task to start one",
            );
            return;
        };

        if rest.is_empty() {
            self.show_goal(&task_id, as_json).await;
        } else {
            self.change_goal(&task_id, rest).await;
        }
    }

    /// Print the goal, its plan and the steps the run still owes.
    async fn show_goal(&mut self, task_id: &str, as_json: bool) {
        match get_command_goal(&self.client, &self.base_url, task_id).await {
            Ok(response) if response.is_success() => {
                let body: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
                if as_json {
                    crate::json_field("goal", body);
                    return;
                }
                let goal = agent_goal::parse_goal(body.get("goal").unwrap_or(&Value::Null));
                match goal {
                    Some(goal) => {
                        let done = body
                            .get("isDone")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        for line in agent_goal::format_goal(task_id, &goal, done) {
                            self.out(&line);
                        }
                    }
                    None => self.out(&format!(
                        "no goal recorded for {task_id} — a page visit, or a run older than goal \
                         mode (every new `agent run` task is a goal task)"
                    )),
                }
            }
            Ok(response) if response.status == 404 => self.out(&format!(
                "no task '{task_id}' on this server (finished and aged out, or another process's task)"
            )),
            Ok(response) => self.out(&format!(
                "could not read the goal of {task_id}: HTTP {} {}",
                response.status,
                truncate(response.body.trim(), 200)
            )),
            Err(error) => self.out(&format!("could not read the goal of {task_id}: {error}")),
        }
    }

    /// Replace the goal of a running task (the operator's channel).
    async fn change_goal(&mut self, task_id: &str, text: &str) {
        let reason = "operator: /goal";
        match post_command_goal(&self.client, &self.base_url, task_id, text, Some(reason)).await {
            Ok(response) if response.is_success() => {
                match agent_goal::parse_goal_change(&response.body) {
                    Ok(change) => {
                        let line = agent_goal::format_goal_change(task_id, &change);
                        self.out(&line);
                    }
                    Err(error) => self.out(&format!("could not read the goal response: {error}")),
                }
            }
            Ok(response) => self.out(&format!(
                "⚠ could not change the goal of {task_id}: HTTP {} {}",
                response.status,
                truncate(response.body.trim(), 200)
            )),
            Err(error) => self.out(&format!("could not change the goal of {task_id}: {error}")),
        }
    }

    /// The fallback report: counters this session kept while following the task.    ///
    /// Honest about its limits — steps the session never saw (a task followed from
    /// its middle, a coding round that outran the poll interval, a backend that
    /// serves no step log at all) are missing, so the numbers can only undercount.
    fn print_local_stats(&self, task_id: &str) {
        let live = self
            .current
            .as_ref()
            .filter(|follower| follower.task_id == task_id)
            .map(|follower| TaskStatsReport {
                task_id: follower.task_id.clone(),
                status: "running".to_string(),
                is_done: false,
                elapsed_ms: Some(follower.elapsed().as_millis() as u64),
                stats: follower.observed.clone(),
                local: true,
                // A locally tallied report never saw the backend's gauges.
                mutations: None,
                read_only_rounds: None,
            });
        // The saved tally belongs to the LAST task: naming another id must not
        // report one task's numbers under another task's name.
        let report = live.or_else(|| {
            self.last_local_stats
                .clone()
                .filter(|report| report.task_id == task_id)
        });

        match report {
            Some(report) if report.stats.events > 0 => self.render_stats(report),
            Some(_) => self.out(&format!(
                "no run statistics for {task_id}: this backend reports neither counters nor a \
                 step log, so nothing was observed"
            )),
            None => self.out(&format!(
                "no run statistics for {task_id}: this backend reports none (an older backend, \
                 a restarted one, or an expired run log)"
            )),
        }
    }

    /// Print a statistics report (human lines, plus the `--json` envelope field).
    fn render_stats(&self, report: TaskStatsReport) {
        let mut payload = report.stats.to_json(report.local);
        payload["taskId"] = json!(report.task_id);
        payload["status"] = json!(report.status);
        payload["isDone"] = json!(report.is_done);
        payload["elapsedMs"] = json!(report.elapsed_ms);
        for line in format_stats_report(&report) {
            self.out(&line);
        }
        crate::json_field("stats", payload);
    }

    /// `/result [--json] [--full]`: the last finished task's payload.
    ///
    /// Human sections by default (`agent_result`), or the `command_result`
    /// envelope as pretty-printed JSON with `--json` — the escape hatch for a
    /// consumer that wants the machine form without re-running the task.
    ///
    /// `--full` keeps the human layout but stops hiding content: no fold line and no
    /// per-section cap (`/result` printed 10 of 25 findings and said "and 15 more",
    /// which is a dead end for the one command that exists to re-read the result).
    async fn print_result(&mut self, argument: &str) {
        let (named, raw, full) = match parse_result_args(argument) {
            Ok(parsed) => parsed,
            Err(usage) => {
                self.out(&usage);
                return;
            }
        };
        let task_id = match named.or_else(|| self.last_task.clone()) {
            Some(task_id) => task_id,
            None => {
                self.out("no finished task yet — /tasks lists the ones this session ran");
                return;
            }
        };
        match get_command_result(&self.client, &self.base_url, &task_id).await {
            Ok(result) if raw => {
                // Pretty-printed, not one 5 KB line: a human reads this too, and the
                // text stays valid JSON for the script that pipes it onward.
                self.out("");
                for line in crate::agent_result::pretty_json(&result).lines() {
                    self.out(line);
                }
            }
            Ok(result) => self.print_payload(&task_id, &result, full),
            Err(error) => self.out(&format!("could not read result of {task_id}: {error}")),
        }
    }

    /// Print a finished task's payload as human sections.
    ///
    /// `command_result` answers with the task envelope plus a `result` object;
    /// printed verbatim it is one multi-KB line of JSON. [`crate::agent_result`]
    /// renders the same data as Summary / Key findings / Files / Data sections,
    /// keeping the envelope's plumbing out of the human path. `/result --json`
    /// still hands a caller the machine form (pretty-printed).
    ///
    /// The model's own `nextSuggestions` are suppressed here: the session prints
    /// them as its numbered follow-up menu right after the payload.
    fn print_payload(&self, task_id: &str, body: &str, full: bool) {
        let lines = crate::agent_result::render_result_text(
            task_id,
            body,
            &crate::agent_result::RenderOptions::default()
                .with_color(color_enabled())
                .with_full(full)
                .with_suggestions(false),
        );
        if lines.is_empty() {
            return;
        }
        self.out("");
        for line in &lines {
            self.out(line);
        }
    }

    async fn cancel_current(&mut self) {
        let Some(follower) = self.current.take() else {
            self.out("no task is running");
            return;
        };
        self.cancel_follower(follower).await;
    }

    /// Cancel one followed task and move the session back to idle.
    async fn cancel_follower(&mut self, follower: TaskFollower) {
        let task_id = follower.task_id.clone();
        let outcome = cancel_task(&self.client, &self.base_url, &task_id).await;
        self.out(&format!("⏹ {outcome}"));
        // Keep the tally: `/stats` on a cancelled task still answers (from the
        // backend when it has counters, from this session otherwise).
        self.release_current(follower, "cancelled", true);
        self.prompt_pending = true;
        // A cancelled run is resumable: offer the continue choice instead of
        // leaving the user to reconstruct the resume command.
        self.last_digest = self.fetch_digest(&task_id).await;
        let progress = status_failure_progress(&self.client, &self.base_url, &task_id).await;
        self.offer_next_after("cancelled", progress.as_ref());
        // A cancelled task can still hold a request the operator never saw.
        if self.access_may_be_requested() || !self.access_seen.is_empty() {
            self.report_pending_access(&task_id, true).await;
        }
    }

    /// Ctrl+C (or a piped 0x03). Returns whether the session should end.
    ///
    /// Three answers instead of one: cancel the running task; with nothing running
    /// but text on the line, clear the line; with an empty line, warn once and
    /// leave on a second press. Before this, Ctrl+C with no live follower ended the
    /// session, so the natural way to throw away a half-typed task kicked the user
    /// out instead.
    async fn interrupt(&mut self, console: &Console, last_ctrl_c: &mut Option<Instant>) -> bool {
        if self.current.is_none() {
            // The live view may have been released while the task still runs (a
            // backend hiccup): ask before deciding there is nothing to cancel.
            if let Some(task_id) = self.running_task().await {
                self.attach_if_detached(&task_id);
            }
        }
        if let Some(follower) = self.current.take() {
            self.cancel_follower(follower).await;
            *last_ctrl_c = None;
            return false;
        }
        if console.clear_draft() {
            // No-echo mode never shows the ^C; say it happened.
            self.out("^C");
            self.prompt_pending = true;
            *last_ctrl_c = None;
            return false;
        }
        let repeat = last_ctrl_c
            .map(|at| at.elapsed() < Duration::from_secs(2))
            .unwrap_or(false);
        if repeat {
            return true;
        }
        *last_ctrl_c = Some(Instant::now());
        self.out("press Ctrl+C again to leave the session (Ctrl+D also leaves)");
        self.prompt_pending = true;
        false
    }

    /// Tab: complete the token before the caret.
    ///
    /// The editor stores the buffer but knows nothing about the session's
    /// commands, so completion lives here: command names, toggle values, task ids
    /// and the folders `/add-dir` may take. One candidate replaces the token (with
    /// the trailing space that lets the user keep typing); several extend it to the
    /// longest common prefix, and when that changes nothing they are listed.
    fn complete_line(&mut self, console: &Console, line: &str, cursor: usize) {
        let chars: Vec<char> = line.chars().collect();
        let cursor = cursor.min(chars.len());
        let mut start = cursor;
        while start > 0 && !chars[start - 1].is_whitespace() {
            start -= 1;
        }
        let token: String = chars[start..cursor].iter().collect();
        let head: String = chars[..start].iter().collect();
        let tail: String = chars[cursor..].iter().collect();
        let command = head.split_whitespace().next().unwrap_or_default();

        let (candidates, suffix) = if head.trim().is_empty() {
            if !token.starts_with('/') {
                return;
            }
            let candidates = SESSION_HELP
                .iter()
                .map(|(name, _, _)| format!("/{name}"))
                .filter(|candidate| candidate.starts_with(&token))
                .collect::<Vec<_>>();
            (candidates, " ")
        } else {
            match command {
                "/coding" | "/quiet" | "/verbose" => (
                    ["on", "off"]
                        .iter()
                        .map(|value| value.to_string())
                        .filter(|value| value.starts_with(&token))
                        .collect(),
                    " ",
                ),
                "/dirs" | "/history" => (
                    ["clear"]
                        .iter()
                        .map(|value| value.to_string())
                        .filter(|value| value.starts_with(&token))
                        .collect(),
                    " ",
                ),
                "/add-dir" => (directory_candidates(&token), ""),
                "/result" | "/resume" | "/rewind" | "/stats" | "/access" | "/approve"
                | "/deny" | "/answer" => (
                    self.task_id_candidates()
                        .into_iter()
                        .filter(|candidate| candidate.starts_with(&token))
                        .collect(),
                    "",
                ),
                _ => (Vec::new(), ""),
            }
        };

        self.apply_completion(console, &head, &token, &tail, &candidates, suffix);
    }

    /// Put one completion on the line, or list what the token could be.
    fn apply_completion(
        &mut self,
        console: &Console,
        head: &str,
        token: &str,
        tail: &str,
        candidates: &[String],
        suffix: &str,
    ) {
        match candidates.len() {
            0 => {}
            1 => {
                let candidate = &candidates[0];
                // A trailing separator is only useful when nothing follows the
                // caret; completing mid-line must not insert a space.
                let separator = if tail.is_empty() { suffix } else { "" };
                let completed = format!("{head}{candidate}{separator}{tail}");
                let caret = head.chars().count()
                    + candidate.chars().count()
                    + separator.chars().count();
                console.set_text(&completed, caret);
            }
            _ => {
                let common = longest_common_prefix(candidates);
                if common.chars().count() > token.chars().count() {
                    let completed = format!("{head}{common}{tail}");
                    let cursor = head.chars().count() + common.chars().count();
                    console.set_text(&completed, cursor);
                    return;
                }
                self.out(&format!("{} candidates:", candidates.len()));
                for candidate in candidates {
                    self.out(&format!("  {candidate}"));
                }
            }
        }
    }

    /// The ids this session can name: the running task, the last one, then the
    /// session's own history newest first.
    fn task_id_candidates(&self) -> Vec<String> {
        let mut ids: Vec<String> = Vec::new();
        if let Some(follower) = self.current.as_ref() {
            ids.push(follower.task_id.clone());
        }
        if let Some(task_id) = self.last_task.as_ref() {
            if !ids.iter().any(|known| known == task_id) {
                ids.push(task_id.clone());
            }
        }
        for value in self.tasks_json.iter().rev() {
            if let Some(task_id) = value.get("taskId").and_then(|v| v.as_str()) {
                if !ids.iter().any(|known| known == task_id) {
                    ids.push(task_id.to_string());
                }
            }
        }
        ids
    }

    /// `/history [n]` / `/history clear`: what earlier sessions were asked to do.
    fn print_history(&mut self, argument: &str) {
        let Some(console) = self.console.as_ref().map(Arc::clone) else {
            self.out("history is kept only for an interactive terminal session");
            return;
        };
        if !console.key_editing() {
            // Piped stdin, `--quiet`, `--json`: no prompt line, so nothing is
            // recorded and nothing should pretend to be.
            self.out("history is kept only when the session owns a terminal; this one has none");
            return;
        }
        let argument = argument.trim();
        if argument == "clear" {
            console.clear_history();
            self.out("history cleared");
            return;
        }
        let count = match argument {
            "" => 20,
            value => match value.parse::<usize>() {
                Ok(count) if count > 0 => count,
                _ => {
                    self.out(&format!(
                        "usage: /history [n] | /history clear (got '{value}')"
                    ));
                    return;
                }
            },
        };
        let entries = console.history();
        if entries.is_empty() {
            self.out("no history yet — tasks submitted from now on are remembered");
            return;
        }
        let start = entries.len().saturating_sub(count);
        self.out(&format!(
            "history ({} of {}):",
            entries.len() - start,
            entries.len()
        ));
        for (offset, entry) in entries[start..].iter().enumerate() {
            self.out(&format!("  {:>3}  {}", start + offset + 1, one_line(entry)));
        }
    }

    fn new_session(&mut self) {
        self.generation += 1;
        self.next_actions.clear();
        let session = self.session_id().unwrap_or_else(|| "default".to_string());
        self.out(&format!(
            "new session: {session} (the next task starts a fresh agent context)"
        ));
        // The newest generation is what a later `--continue` should resume.
        self.record_session();
    }

    fn set_coding(&mut self, argument: &str) {
        let Some(value) = parse_toggle(argument) else {
            self.out(&format!(
                "usage: /coding [on|off] (got '{}')",
                argument.trim()
            ));
            return;
        };
        self.coding = value.unwrap_or(!self.coding);
        self.out(&format!(
            "coding mode {}",
            if self.coding { "on" } else { "off" }
        ));
    }

    /// `/add-dir <dir>`: grant the following tasks an extra folder besides their
    /// workspace, exactly like `--add-dir` on the command line.
    ///
    /// A long session often discovers mid-way that the work lives in another
    /// checkout or corpus. Restarting the session (and losing the agent context the
    /// user is steering) to add one folder is the wrong trade, so the grant is a
    /// live knob like `/coding` and `/noop-limit`. Without an argument it lists
    /// what is in effect instead of guessing.
    ///
    /// The folder is resolved here (relative to this shell's directory, `~`
    /// expanded) and validated by the backend when the next task starts — the
    /// backend is the only side that knows whether it exists, which matters when
    /// it runs on another machine.
    fn add_dir(&mut self, argument: &str) {
        let argument = argument.trim();
        if argument.is_empty() {
            self.print_dirs("");
            return;
        }
        let resolved = crate::commands::resolve_add_dir(argument);
        if self.add_dirs.iter().any(|dir| dir == &resolved) {
            self.out(&format!("already granted: {resolved}"));
            return;
        }
        self.add_dirs.push(resolved.clone());
        self.out(&format!(
            "added: {resolved} — readable, writable and usable as a shell working directory for the next tasks"
        ));
        self.out("  (the backend checks it exists when they start; /dirs lists the grants)");
    }

    /// `/dirs [clear]`: the folders granted in this session, or drop all of them.
    fn print_dirs(&mut self, argument: &str) {
        if argument.trim() == "clear" {
            let count = self.add_dirs.len();
            self.add_dirs.clear();
            self.out(&format!(
                "cleared {count} granted folder(s) — the next tasks run in their workspace only"
            ));
            return;
        }
        if !argument.trim().is_empty() {
            self.out(&format!(
                "usage: /dirs [clear] — list the granted folders, or drop them all (got '{}')",
                argument.trim()
            ));
            return;
        }
        if self.add_dirs.is_empty() {
            self.out("no extra folders granted — add one with /add-dir <dir> (workspace only)");
            return;
        }
        self.out(&format!("granted folders ({}, this session):", self.add_dirs.len()));
        for dir in &self.add_dirs {
            self.out(&format!("  {dir}"));
        }
        self.out("  the access preset still decides whether anything may be written there");
    }

    /// `/quiet [on|off]`: silence the session's human lines without restarting it.
    ///
    /// The same effect as the global `-q` — the step renderer included — but
    /// scoped to the rest of this session. A bare `/quiet` toggles (format plan
    /// P2-4).
    fn set_quiet(&mut self, argument: &str) {
        let Some(value) = parse_toggle(argument) else {
            self.out(&format!(
                "usage: /quiet [on|off] (got '{}')",
                argument.trim()
            ));
            return;
        };
        self.quiet = value.unwrap_or(!self.quiet);
        if let Some(follower) = self.current.as_mut() {
            follower.renderer.quiet = self.quiet;
        }
        // `out` is gated by the flag just changed: the confirmation goes to the
        // raw printer so `/quiet on` still says what happened, once.
        crate::print_stdout_line(if self.quiet {
            "quiet on — steps and human lines stop"
        } else {
            "quiet off — steps and human lines resume"
        });
    }

    /// `/verbose [on|off]`: also print round markers and fast successful tools.
    ///
    /// Off by default: a long run has hundreds of rounds, and the tool lines that
    /// already print show the work. This is the troubleshooting view (format plan
    /// P2-2).
    fn set_verbose(&mut self, argument: &str) {
        let Some(value) = parse_toggle(argument) else {
            self.out(&format!(
                "usage: /verbose [on|off] (got '{}')",
                argument.trim()
            ));
            return;
        };
        self.verbose = value.unwrap_or(!self.verbose);
        if let Some(follower) = self.current.as_mut() {
            follower.renderer.verbose = self.verbose;
        }
        self.out(&format!(
            "verbose {}",
            if self.verbose {
                "on — round markers and every tool result"
            } else {
                "off"
            }
        ));
    }

    /// `/intent [on|off]`: render the purpose the model states for the next step.
    ///
    /// The switch covers both halves of the feature on purpose: the line exists only
    /// because the model was asked to write it, so hiding it while still paying for
    /// the instruction would be the worst of both. It is sent with every subsequent
    /// task of this session ([`Self::payload_with`]).
    fn set_intent(&mut self, argument: &str) {
        let Some(value) = parse_toggle(argument) else {
            self.out(&format!(
                "usage: /intent [on|off] (got '{}')",
                argument.trim()
            ));
            return;
        };
        self.show_intent = value.unwrap_or(!self.show_intent);
        // `intent_override=None` means "never touched it, keep the server default"
        // (see the `intent_override` field docs). `/intent on` restores that default;
        // `/intent off` forces the backend to skip the intent-generation instructions.
        self.intent_override = if self.show_intent { None } else { Some(false) };
        if let Some(follower) = self.current.as_mut() {
            follower.renderer.show_intent = self.show_intent;
        }
        self.out(&format!(
            "intent {}",
            if self.show_intent {
                "on — the model states the purpose of each next step"
            } else {
                "off — no intent line, and the backend stops asking for it"
            }
        ));
    }

    /// `/tools [on|off]`: render the tool call/result lines.
    ///
    /// Pure client-side: the steps are always recorded by the backend, so turning it
    /// back on shows the following ones immediately.
    fn set_tool_calls(&mut self, argument: &str) {
        let Some(value) = parse_toggle(argument) else {
            self.out(&format!(
                "usage: /tools [on|off] (got '{}')",
                argument.trim()
            ));
            return;
        };
        self.show_tool_calls = value.unwrap_or(!self.show_tool_calls);
        if let Some(follower) = self.current.as_mut() {
            follower.renderer.show_tool_calls = self.show_tool_calls;
        }
        self.out(&format!(
            "tool calls {}",
            if self.show_tool_calls { "on" } else { "off" }
        ));
    }

    fn set_noop_limit(&mut self, argument: &str) {
        if argument.is_empty() {
            self.noop_limit = None;
            self.out("noop limit reset to the server default");
            return;
        }
        match argument.parse::<i64>() {
            Ok(limit) if limit > 0 => {
                self.noop_limit = Some(limit);
                self.out(&format!("noop limit set to {limit}"));
            }
            _ => self.out(&format!(
                "usage: /noop-limit <positive integer> (got '{argument}')"
            )),
        }
    }

    // -----------------------------------------------------------------------
    // Task-scoped LLM overrides (/provider, /model, /effort, /llm)
    // -----------------------------------------------------------------------

    /// The 12 most-used providers in providers.json, as canonical lower-case names.
    /// `/provider` without arguments prints this list with numbers so the user can
    /// pick `3` instead of typing the name.  Order matches the dropdown on the web UI.
    ///
    /// Selection rationale: 5 China domestic leaders (deepseek, moonshot, volcengine,
    /// bailian, zhipu), 4 international leaders (openai, anthropic, gemini, mistral),
    /// 2 routing/aggregators (openrouter, groq), 1 niche but distinct (xai).
    /// The remaining 9 providers in providers.json (minimax, hunyuan, qianfan,
    /// together, perplexity, fireworks, baichuan, yi, stepfun) are available via
    /// free-text input — type them directly.
    const TOP_PROVIDERS: &[&'static str] = &[
        "deepseek", "openrouter", "openai", "anthropic", "moonshot",
        "volcengine", "bailian", "zhipu", "gemini", "mistral", "xai", "groq",
    ];

    /// Aliases → canonical providerName (mirrors providers.json's
    /// `canonicalAliases` field).  Users typing `/provider claude` expect
    /// anthropic; `/provider google` expects gemini.
    const ALIAS_TO_CANONICAL: &[(&'static str, &'static str)] = &[
        ("claude", "anthropic"),
        ("dashscope", "bailian"),
        ("google", "gemini"),
        ("qwen", "bailian"),       // people often say "qwen" instead of "bailian"
    ];

    /// Resolve a free-text provider name (or alias) to its canonical name.
    /// Returns the input lowercased if no alias matches (free-text providers
    /// not in TOP_PROVIDERS are fine — they're just not in the numbered list).
    fn resolve_provider_name(input: &str) -> String {
        let lower = input.trim().to_lowercase();
        for (alias, canonical) in Self::ALIAS_TO_CANONICAL {
            if alias == &lower {
                return (*canonical).to_string();
            }
        }
        lower
    }

    /// Each top-12 provider → curated list of well-known model names users can pick.
    /// First entry is providers.json's defaultModel; the rest are popular alternatives.
    /// `/model` (no args, provider set) lists them with numbers.
    fn provider_models(provider: &str) -> &'static [&'static str] {
        match provider {
            "deepseek"    => &["deepseek-flash", "deepseek-v4-flash", "deepseek-v4-pro"],
            "openrouter"  => &["openai/gpt-6.1-sol", "openai/gpt-6-astra", "anthropic/claude-sonnet-5.5", "anthropic/claude-opus-5.5",
                               "google/gemini-3.8-flash", "deepseek/deepseek-flash", "moonshotai/kimi-k3.1-pro", "x-ai/grok-4.7"],
            "openai"      => &["gpt-6.1-sol", "gpt-6-astra", "gpt-6-sol", "gpt-6-luna"],
            "anthropic"   => &["claude-sonnet-5.5", "claude-opus-5.5", "claude-haiku-5.5", "claude-fable-5.1"],
            "moonshot"    => &["kimi-k3.1-pro", "kimi-k3.1-pro-highspeed", "kimi-k3"],
            "volcengine"  => &["doubao-seed-2-1-pro-260915"],
            "bailian"     => &["qwen3.8-max", "qwen3.8-flash", "qwen3.7-max"],
            "zhipu"       => &["glm-5.3", "glm-5.3-flash"],
            "gemini"      => &["gemini-3.8-flash", "gemini-3.6-flash"],
            "mistral"     => &["mistral-large-4", "mistral-small-2603"],
            "xai"         => &["grok-4.5", "grok-4.7"],
            "groq"        => &["openai/gpt-oss-120b", "openai/gpt-oss-20b"],
            _             => &[],
        }
    }

    /// Valid `reasoningEffort` values — the backend/provider accepts anything, but
    /// we warn on values outside this list so the user knows their model may not
    /// honour it rather than silently pay for nothing.
    const VALID_EFFORT_VALUES: &[&'static str] = &["low", "medium", "high", "off"];

    /// Reset keyword list — any of these (or blank) clears the override.
    const RESET_KEYWORDS: &[&'static str] = &["off", "default", "reset", "none", "clear"];

    /// `/provider` (no args) → print numbered list of TOP_PROVIDERS.
    /// `/provider 3` → set to TOP_PROVIDERS[2].
    /// `/provider deepseek` → set free-text name.
    /// `/provider off` → reset to server default (reset keywords only, blank = list).
    fn set_provider(&mut self, argument: &str) {
        let trimmed = argument.trim();
        // 1) blank → numbered list (the whole point of a dropdown!)
        if trimmed.is_empty() {
            self.out(&format!(
                "Top-{} providers — pick by number, alias, or type a name:",
                Self::TOP_PROVIDERS.len()
            ));
            for (i, name) in Self::TOP_PROVIDERS.iter().enumerate() {
                let marker = if Some(name.as_ref()) == self.provider_override.as_deref() { " ← current" } else { "" };
                self.out(&format!("  {:>2}. {}{}", i + 1, name, marker));
            }
            self.out("  aliases: claude→anthropic, dashscope→bailian, google→gemini, qwen→bailian");
            self.out("  use: /provider 3   or   /provider claude   or   /provider deepseek   or   /provider off");
            return;
        }
        // 2) reset keywords
        if Self::RESET_KEYWORDS.contains(&trimmed.to_lowercase().as_str()) {
            if self.provider_override.take().is_some() {
                self.out("provider reset to the server default");
            } else {
                self.out("provider is already at the server default");
            }
            // Provider reset → model must reset too (old model doesn't belong to default provider).
            if self.model_override.take().is_some() {
                self.out("  (model reset to provider default)");
            }
            return;
        }
        // 3) number → index into TOP_PROVIDERS
        if let Ok(idx) = trimmed.parse::<usize>() {
            let one_based = idx;
            match Self::TOP_PROVIDERS.get(one_based.saturating_sub(1)) {
                Some(name) => {
                    let name_str = (*name).to_string();
                    self.provider_override = Some(name_str.clone());
                    if self.model_override.take().is_some() {
                        self.out(&format!("provider set to '{name_str}' (model reset to provider default)"));
                    } else {
                        self.out(&format!("provider set to '{name_str}' (applies to every task of this session)"));
                    }
                }
                None => self.out(&format!(
                    "no provider numbered {one_based}; valid range: 1-{}",
                    Self::TOP_PROVIDERS.len()
                )),
            }
            return;
        }
        // 4) free-text name (resolve alias first — e.g. "claude" → "anthropic")
        let resolved = Self::resolve_provider_name(trimmed);
        let alias_applied = resolved != trimmed.to_lowercase();
        let is_top = Self::TOP_PROVIDERS.contains(&resolved.as_str());
        self.provider_override = Some(resolved.clone());
        let alias_hint = if alias_applied {
            format!(" (alias '{trimmed}' → '{resolved}')")
        } else {
            String::new()
        };
        if is_top {
            self.out(&format!(
                "provider set to '{resolved}'{alias_hint} (applies to every task of this session)"
            ));
        } else {
            self.out(&format!(
                "provider set to '{resolved}'{alias_hint} (not in the top-{} list — make sure it exists in providers.json)",
                Self::TOP_PROVIDERS.len()
            ));
        }
        if self.model_override.take().is_some() {
            self.out("  (model reset to provider default)");
        }
    }

    /// `/model` (no args) → numbered list of models for the current provider.
    /// `/model 2` → pick by number.
    /// `/model <name>` → free-text.
    /// `/model off` → reset to provider default.
    fn set_model(&mut self, argument: &str) {
        let trimmed = argument.trim();
        // 1) blank → list (but need a provider first!)
        if trimmed.is_empty() {
            match self.provider_override.as_deref() {
                Some(provider) => {
                    let list = Self::provider_models(provider);
                    if list.is_empty() {
                        self.out(&format!("provider '{provider}' has no curated model list — use free-text /model <name>"));
                        return;
                    }
                    self.out(&format!("Models for '{provider}' — pick by number, or type a name:"));
                    for (i, name) in list.iter().enumerate() {
                        let marker = if Some(name.as_ref()) == self.model_override.as_deref() { " ← current" } else { "" };
                        self.out(&format!("  {:>2}. {}{}", i + 1, name, marker));
                    }
                    self.out("  use: /model 2   or   /model deepseek-flash   or   /model off");
                }
                None => {
                    self.out("⚠ no provider set — use /provider first, or /model <name> for free-text");
                }
            }
            return;
        }
        // 2) reset keywords
        if Self::RESET_KEYWORDS.contains(&trimmed.to_lowercase().as_str()) {
            if self.model_override.take().is_some() {
                self.out("model reset to the provider's default");
            } else {
                self.out("model is already at the provider's default");
            }
            return;
        }
        let provider = match self.provider_override.as_deref() {
            Some(p) => p,
            None => {
                // Numbers need a provider; free-text still allowed (advanced).
                if trimmed.parse::<usize>().is_ok() {
                    self.out("⚠ no provider set — can't pick model by number without one");
                    return;
                }
                ""
            }
        };
        // 3) number → index into provider's list
        if let Ok(idx) = trimmed.parse::<usize>() {
            let list = Self::provider_models(provider);
            if list.is_empty() {
                self.out(&format!("no curated model list for provider '{provider}' — use free-text /model <name>"));
                return;
            }
            let one_based = idx;
            match list.get(one_based.saturating_sub(1)) {
                Some(name) => {
                    let name_str = (*name).to_string();
                    self.model_override = Some(name_str.clone());
                    self.out(&format!(
                        "model set to '{name_str}' (applies to every task of this session)"
                    ));
                }
                None => self.out(&format!(
                    "no model numbered {one_based} for '{provider}'; valid range: 1-{}",
                    list.len()
                )),
            }
            return;
        }
        // 4) free-text
        let name = trimmed.to_string();
        let list = Self::provider_models(provider);
        if !list.is_empty() && !list.contains(&name.as_str()) {
            self.out(&format!(
                "⚠ '{name}' is not in '{provider}''s curated list — it will be passed through, but check providers.json has it."
            ));
        }
        self.model_override = Some(name.clone());
        self.out(&format!("model set to '{name}' (applies to every task of this session)"));
    }

    /// `/effort` (no args) → numbered list: 1=low 2=medium 3=high 4=off.
    /// `/effort 2` → pick by number. `/effort off` → reset.
    fn set_effort(&mut self, argument: &str) {
        let trimmed = argument.trim();
        // 1) blank → numbered list
        if trimmed.is_empty() {
            self.out("Reasoning effort (thinking intensity) — pick by number, or type a name:");
            for (i, name) in Self::VALID_EFFORT_VALUES.iter().enumerate() {
                let marker = if Some(name.as_ref()) == self.reasoning_effort_override.as_deref() { " ← current" } else { "" };
                self.out(&format!("  {:>2}. {}{}", i + 1, name, marker));
            }
            self.out("  use: /effort 2   or   /effort high   or   /effort off");
            return;
        }
        // 2) reset keywords
        if Self::RESET_KEYWORDS.contains(&trimmed.to_lowercase().as_str()) {
            if self.reasoning_effort_override.take().is_some() {
                self.out("reasoning effort reset to the model's default");
            } else {
                self.out("reasoning effort is already at the model's default");
            }
            return;
        }
        // 3) number → VALID_EFFORT_VALUES
        if let Ok(idx) = trimmed.parse::<usize>() {
            let one_based = idx;
            match Self::VALID_EFFORT_VALUES.get(one_based.saturating_sub(1)) {
                Some(name) => {
                    let name_str = (*name).to_string();
                    self.reasoning_effort_override = Some(name_str.clone());
                    self.out(&format!("reasoning effort set to '{name_str}' (applies to every task of this session)"));
                }
                None => self.out(&format!(
                    "no effort numbered {one_based}; valid range: 1-{} (low, medium, high, off)",
                    Self::VALID_EFFORT_VALUES.len()
                )),
            }
            return;
        }
        // 4) free-text
        let lower = trimmed.to_lowercase();
        if !Self::VALID_EFFORT_VALUES.contains(&lower.as_str()) {
            self.out(&format!(
                "⚠ '{trimmed}' is not one of the standard values (low, medium, high, off). \
                 The backend will pass it through, but the model may ignore it. Proceeding anyway."
            ));
        }
        self.reasoning_effort_override = Some(lower.clone());
        self.out(&format!("reasoning effort set to '{lower}' (applies to every task of this session)"));
    }

    /// `/llm`: print the current provider/model/effort overrides (or "using server default"
    /// where no override is set).
    fn show_llm_overrides(&self) {
        let provider = self.provider_override.as_deref().unwrap_or("(server default)");
        let model = self.model_override.as_deref().unwrap_or("(provider default)");
        let effort = self.reasoning_effort_override.as_deref().unwrap_or("(model default)");
        self.out(&format!("provider: {provider}"));
        self.out(&format!("model:    {model}"));
        self.out(&format!("effort:   {effort}"));
    }

    /// `/events [n]`: the newest [n] raw step events (default 20).
    async fn print_events(&mut self, argument: &str) {
        let count = match argument.trim() {
            "" => 20usize,
            value => match value.parse::<usize>() {
                Ok(parsed) if parsed > 0 => parsed.min(EVENTS_PAGE_LIMIT),
                _ => {
                    self.out(&format!(
                        "usage: /events [positive integer] (got '{value}')"
                    ));
                    return;
                }
            },
        };

        let (task_id, cursor) = match self.current.as_ref() {
            Some(follower) => (Some(follower.task_id.clone()), follower.after),
            None => (self.last_task.clone(), self.last_task_seq),
        };
        let Some(task_id) = task_id else {
            self.out("no task yet");
            return;
        };

        // Fetch the page that ENDS at the newest step: asking from cursor 0 would
        // show the oldest page of a long run instead of what just happened.
        let after = cursor.saturating_sub(count as u64);
        match get_command_events(&self.client, &self.base_url, &task_id, after, count).await {
            Ok(response) if response.is_success() => {
                match parse_events_page(&response.body) {
                    Ok(page) => {
                        let start = page.events.len().saturating_sub(count);
                        for event in &page.events[start..] {
                            self.out(&event.to_json(&task_id).to_string());
                        }
                    }
                    Err(error) => self.out(&format!("could not read events: {error}")),
                }
            }
            Ok(response) if response.is_missing_endpoint() => {
                self.out("this backend has no events endpoint")
            }
            Ok(response) => self.out(&format!(
                "could not read events: HTTP {}",
                response.status
            )),
            Err(error) => self.out(&format!("could not read events: {error}")),
        }
    }
}

/// Strip terminal control noise from a line read from stdin.
///
/// On Windows the console line editor consumes arrow keys before the CLI ever
/// sees them. On a Unix cooked terminal it does not: arrow keys arrive as CSI
/// sequences (`ESC [ A` …), function keys as SS3 sequences (`ESC O P` …), and
/// Ctrl+Space as a NUL byte. Those bytes used to be forwarded to
/// `POST /api/commands/{id}/input` verbatim and became part of the prompt the
/// model saw. Drop them here, at the single point where interactive user input
/// enters the session.
///
/// String-valued escapes matter as much as key escapes: an OSC title change is
/// `ESC ] 0 ; title BEL`, and stripping only the two introducer bytes turned the
/// payload (`0;title`) into prompt text. OSC/DCS/SOS/PM/APC and their C1 forms
/// are skipped up to their terminator instead.
fn sanitize_stdin_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => skip_escape(&mut chars),
            // C1 controls are the 8-bit spelling of the same escapes.
            '\u{9b}' => skip_csi(&mut chars),
            '\u{9d}' => skip_string_escape(&mut chars, true),
            '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}' => skip_string_escape(&mut chars, false),
            // A literal tab is harmless; every other control character is
            // terminal noise (DEL, stray CR, non-introducer C1 controls …).
            '\t' => out.push('\t'),
            // NUL (Ctrl+Space) separates words instead of gluing them together.
            '\0' => out.push(' '),
            c if c.is_control() => {}
            // U+FFFD is what lossy UTF-8 decoding leaves for a byte the input
            // stream could not carry; it is noise, not user text.
            '\u{fffd}' => {}
            c => out.push(c),
        }
    }
    out
}

/// Sanitize task text submitted to the backend.
///
/// Unlike a single stdin line this keeps the line structure: a multi-line task
/// must not be flattened into one paragraph. Both the interactive session and
/// the one-shot `agent run` form submit through this function, so a task built
/// from a pasted line cannot smuggle terminal escapes into the model prompt.
pub(crate) fn sanitize_task_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(&sanitize_stdin_line(line));
    }
    out.trim().to_string()
}

/// Skip one escape sequence whose introducer (`ESC`) was just consumed.
fn skip_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    match chars.peek().copied() {
        // CSI: parameters/intermediates, then a final byte in 0x40..=0x7E
        // (arrows, Home/End, Del, bracketed paste …).
        Some('[') => {
            chars.next();
            skip_csi(chars);
        }
        // OSC: a string command terminated by BEL or ST (`ESC \`).
        Some(']') => {
            chars.next();
            skip_string_escape(chars, true);
        }
        // DCS, SOS, PM, APC: string commands terminated by ST only.
        Some('P') | Some('X') | Some('^') | Some('_') => {
            chars.next();
            skip_string_escape(chars, false);
        }
        // SS3: ESC 'O' and one final byte (F1–F4, keypad, arrows).
        Some('O') => {
            chars.next();
            let _ = chars.next();
        }
        // Any other two-byte escape (Alt+key) — or a lone ESC.
        Some(_) => {
            chars.next();
        }
        None => {}
    }
}

/// Skip the rest of a CSI sequence: parameters/intermediates up to the final
/// byte in 0x40..=0x7E.
fn skip_csi(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    for next in chars.by_ref() {
        if ('@'..='~').contains(&next) {
            break;
        }
    }
}

/// Skip a string-valued escape (OSC, DCS, SOS, PM, APC) up to its terminator.
///
/// `bel_terminates` is true for OSC, which some terminals close with BEL; DCS and
/// friends are only closed by ST (`ESC \`, or the C1 form U+009C). An unterminated
/// string is dropped to the end of the line rather than leaked as text.
fn skip_string_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, bel_terminates: bool) {
    while let Some(next) = chars.next() {
        match next {
            '\u{9c}' => break,
            '\x07' if bel_terminates => break,
            '\x1b' => {
                if chars.peek() == Some(&'\\') {
                    chars.next();
                }
                break;
            }
            _ => {}
        }
    }
}

/// Decode and sanitize one raw stdin line.
///
/// `read_until` hands back bytes: a single invalid UTF-8 byte used to make
/// `lines()` return `Err`, which killed the reader thread and ended the session.
/// Lossy decoding keeps the session alive, and the sanitizer drops the U+FFFD
/// markers, so the bad byte is lost instead of the whole line.
fn sanitize_stdin_bytes(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    sanitize_stdin_line(text.trim_end_matches(['\n', '\r']))
}

/// SIGTERM / SIGHUP as one awaitable, so a killed session restores the terminal.
///
/// Terminating without a handler leaves the tty in cbreak mode (the settings are
/// device state, not process state). Windows has neither signal: there the future
/// never resolves and Ctrl+C / `/quit` remain the only exits.
struct TerminationSignals {
    #[cfg(unix)]
    terminate: Option<tokio::signal::unix::Signal>,
    #[cfg(unix)]
    hangup: Option<tokio::signal::unix::Signal>,
}

impl TerminationSignals {
    fn new() -> Self {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            Self {
                terminate: signal(SignalKind::terminate()).ok(),
                hangup: signal(SignalKind::hangup()).ok(),
            }
        }
        #[cfg(not(unix))]
        {
            Self {}
        }
    }

    /// Resolves on the first termination signal (or never).
    async fn recv(&mut self) {
        #[cfg(unix)]
        {
            match (self.terminate.as_mut(), self.hangup.as_mut()) {
                (Some(terminate), Some(hangup)) => {
                    tokio::select! {
                        _ = terminate.recv() => {}
                        _ = hangup.recv() => {}
                    }
                }
                (Some(terminate), None) => {
                    terminate.recv().await;
                }
                (None, Some(hangup)) => {
                    hangup.recv().await;
                }
                (None, None) => std::future::pending::<()>().await,
            }
        }
        #[cfg(not(unix))]
        {
            std::future::pending::<()>().await
        }
    }
}

/// Route one human line through the interactive console, when a session owns the
/// terminal.
///
/// Returns `false` when no console is installed — piped sessions, `--json`, and
/// every non-interactive command — so the caller writes the line itself and the
/// machine-facing output stays byte-exact.
pub(crate) fn write_human_line(line: &str) -> bool {
    line_editor::write_human_line(line)
}

/// Read stdin lines on a dedicated thread and forward them to the async loop.
///
/// A plain thread (not `spawn_blocking`) because the read is blocking for the
/// whole session: the thread exits at EOF, and the process exits when the
/// session ends, so a pending read can never leak past the CLI.
///
/// `key_editing` says the terminal hands us individual keys (cbreak mode is on):
/// then the console decodes them into line edits. Piped stdin — and a console
/// that never entered cbreak mode — keeps the line-oriented reader and its
/// sanitiser.
fn spawn_stdin_reader(
    console: Arc<Console>,
    key_editing: bool,
) -> tokio::sync::mpsc::UnboundedReceiver<Input> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        // A TTY hands us the bytes of special keys: read them one key at a time
        // and let the console turn ←/→/Home/Del/Shift+Space into line edits.
        if key_editing && console.enabled() {
            let mut buffer = [0u8; 256];
            loop {
                match stdin.read(&mut buffer) {
                    Ok(0) => return,
                    Ok(read) => {
                        for input in console.feed(&buffer[..read]) {
                            if tx.send(input).is_err() {
                                return;
                            }
                        }
                    }
                    Err(_) => return,
                }
            }
        }
        let mut buffer = Vec::new();
        loop {
            buffer.clear();
            match stdin.read_until(b'\n', &mut buffer) {
                Ok(0) => return,
                Ok(_) => {
                    if tx.send(Input::Line(sanitize_stdin_bytes(&buffer))).is_err() {
                        return;
                    }
                }
                Err(_) => return,
            }
        }
    });
    rx
}

/// Run the interactive session (`agent run -i`).
///
/// The optional `task` runs immediately; the session then waits for input.
/// Non-TTY stdin is supported (no banner, no prompt), which is what keeps this
/// testable from a piped harness.
pub async fn run_interactive(
    client: &Client,
    base_url: &str,
    params: &Value,
    session_name: Option<&str>,
) -> Result<(), String> {
    let initial_task = params
        .get("task")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let continue_session = params
        .get("continueSession")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    // Read the record only when asked to continue: a plain `-i` must not depend on
    // the state directory for the session it submits to.
    let recorded = if continue_session {
        crate::state::read_interactive_session()
    } else {
        None
    };
    let resumed = resolve_continued_session(continue_session, session_name, recorded)?;
    if continue_session && resumed.is_none() {
        crate::print_stdout_line(
            "no interactive session recorded yet — starting a new one (the next /quit records \
             it, and --continue resumes it)",
        );
    }
    // The first turn runs in the recorded session when continuing, else in the
    // CLI's current session (attached browser / `-s` slot / SWARM); `/new` derives a
    // fresh generation instead.
    let initial_session = resumed
        .as_ref()
        .map(|note| note.session_id.clone())
        .or_else(|| crate::resolve_agent_session_id(session_name));
    Repl::new(client, base_url, params, session_name)
        .with_initial_session(initial_session)
        .with_resumed(resumed.map(|note| note.recorded_at))
        .run(initial_task)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: &str) -> TaskEvent {
        TaskEvent {
            seq: 1,
            kind: kind.to_string(),
            ..Default::default()
        }
    }

    /// The interactive turn submits to the CLI's recorded session id (the
    /// attached browser), not to the `-s` name the backend may never have seen.
    #[test]
    fn interactive_session_prefers_the_recorded_session_id() {
        let client = Client::new();
        let params = serde_json::json!({});
        let mut repl = Repl::new(&client, "http://127.0.0.1:1", &params, None)
            .with_initial_session(Some("s-attached".to_string()));
        assert_eq!(repl.session_id().as_deref(), Some("s-attached"));

        // `/new` derives a fresh generation name instead of reusing the attached
        // session, so the original browser is never overwritten.
        repl.new_session();
        assert_eq!(
            repl.session_id(),
            Some(format!("{}-1", interactive_session_base()))
        );
    }

    /// The prompt line is drawn only on a terminal on both ends.
    ///
    /// `-i | tee log` used to be enough to take the terminal (stdin was a TTY),
    /// and the prompt plus the erase/redraw escape sequences ended up in the log.
    #[test]
    fn a_piped_stdout_never_gets_the_prompt_line() {
        assert!(prompt_owner(true, true, true));
        assert!(
            !prompt_owner(true, false, true),
            "`agent run -i | tee log` must not draw a prompt into the pipe"
        );
        assert!(!prompt_owner(false, true, true), "piped stdin has no prompt line");
        assert!(!prompt_owner(true, true, false), "--quiet / --json leave stdout to the machine");
    }

    /// A console a test can drive: enabled, key-editing, output thrown away.
    fn test_console() -> Arc<line_editor::Console> {
        line_editor::Console::with_sink("agent> ", true, true, 100, Box::new(std::io::sink()))
    }

    fn test_repl() -> Repl {
        let client = Client::new();
        let params = serde_json::json!({});
        Repl::new(&client, "http://127.0.0.1:1", &params, None)
    }

    /// Tab completes a command name the user started, with the trailing space that
    /// lets them keep typing its argument.
    #[test]
    fn tab_completes_a_session_command() {
        let mut repl = test_repl();
        let console = test_console();
        repl.complete_line(&console, "/rewi", 5);
        assert_eq!(console.text(), "/rewind ");
        assert_eq!(console.cursor(), 8);
    }

    /// Several candidates: the line grows to the longest common prefix, and a
    /// second Tab (nothing more to add) lists them instead of guessing.
    #[test]
    fn tab_extends_a_command_to_the_common_prefix() {
        let mut repl = test_repl();
        let console = test_console();
        repl.complete_line(&console, "/sta", 4);
        assert_eq!(console.text(), "/stat");
        assert_eq!(console.cursor(), 5);
    }

    /// A toggle takes on/off, so `/coding on<Tab>` finishes the word.
    #[test]
    fn tab_completes_a_toggle_value() {
        let mut repl = test_repl();
        let console = test_console();
        repl.complete_line(&console, "/coding on", 10);
        assert_eq!(console.text(), "/coding on ");
    }

    /// The ids `/result`, `/resume`, `/rewind` and `/stats` accept are the ones
    /// this session ran, so Tab offers them instead of asking the user to retype.
    #[test]
    fn tab_completes_a_task_id_from_this_session() {
        let mut repl = test_repl();
        repl.tasks_json.push(json!({"taskId": "5b0c3f2a", "status": "done"}));
        let console = test_console();
        repl.complete_line(&console, "/result 5b", 10);
        assert_eq!(console.text(), "/result 5b0c3f2a");
        assert_eq!(console.cursor(), 16);
    }

    /// A task (not a command) has no grammar to complete: Tab must not rewrite it.
    #[test]
    fn tab_leaves_a_task_alone() {
        let mut repl = test_repl();
        let console = test_console();
        repl.complete_line(&console, "summarize the page", 18);
        assert_eq!(console.text(), "");
    }

    #[test]
    fn the_common_prefix_of_completions_is_what_they_share() {
        let candidates = vec!["/status".to_string(), "/stats".to_string()];
        assert_eq!(longest_common_prefix(&candidates), "/stat");
        let distinct = vec!["/new".to_string(), "/quit".to_string()];
        assert_eq!(longest_common_prefix(&distinct), "/");
        assert_eq!(longest_common_prefix(&[]), "");
    }

    /// `/add-dir` only takes existing folders, so Tab lists subdirectories and
    /// leaves the separator on for another Tab.
    #[test]
    fn tab_completes_a_folder_for_add_dir() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir_all(dir.path().join("alpha")).expect("mkdir");
        std::fs::create_dir_all(dir.path().join("beta")).expect("mkdir");
        std::fs::write(dir.path().join("not-a-folder.txt"), b"x").expect("file");

        let token = format!("{}/a", dir.path().display());
        let candidates = directory_candidates(&token);
        assert_eq!(candidates.len(), 1, "{candidates:?}");
        assert!(
            candidates[0].ends_with("/alpha/") || candidates[0].ends_with("\\alpha/"),
            "{candidates:?}"
        );
    }

    /// Ctrl+C with a typed line clears the line instead of ending the session; on
    /// an empty line it warns once and the second press leaves.
    #[tokio::test]
    async fn ctrl_c_clears_a_typed_line_then_leaves_on_the_second_empty_press() {
        let mut repl = test_repl();
        let console = test_console();
        console.feed(b"half a task");
        let mut last_ctrl_c = None;

        assert!(
            !repl.interrupt(&console, &mut last_ctrl_c).await,
            "clearing a line must not end the session"
        );
        assert_eq!(console.text(), "");
        assert!(last_ctrl_c.is_none(), "the first press does not arm the exit");

        assert!(
            !repl.interrupt(&console, &mut last_ctrl_c).await,
            "the first press on an empty line only warns"
        );
        assert!(last_ctrl_c.is_some());
        assert!(
            repl.interrupt(&console, &mut last_ctrl_c).await,
            "a second press leaves"
        );
    }

    /// The prompt is not decoration: it says whether the next line is a task or a
    /// message to the running one, how many messages are still queued, and whether
    /// an access request is waiting for the operator.
    #[test]
    fn the_prompt_says_what_the_next_line_will_do() {
        let mut repl = test_repl();
        assert_eq!(repl.prompt_text(), "agent> ");
        repl.current = Some(TaskFollower::new("t1", false, false, false));
        assert_eq!(repl.prompt_text(), "steer> ");
        repl.accepted_steers = 2;
        assert_eq!(repl.prompt_text(), "steer[2]> ");
        if let Some(follower) = repl.current.as_mut() {
            follower.resolved_steers = 1;
        }
        assert_eq!(repl.prompt_text(), "steer[1]> ");
        repl.access_pending = 1;
        assert_eq!(repl.prompt_text(), "steer!> ");
        repl.current = None;
        assert_eq!(repl.prompt_text(), "agent> ");
    }

    /// `/tasks`: the running task first, then this session's tasks newest first,
    /// each with the text a person recognizes.
    #[test]
    fn session_tasks_are_listed_newest_first_with_their_text() {
        let mut repl = test_repl();
        repl.tasks_json.push(json!({
            "taskId": "old", "status": "done", "elapsedMs": 18400, "task": "collect prices"
        }));
        repl.tasks_json.push(json!({
            "taskId": "new", "status": "failed", "elapsedMs": 2100, "task": "compare plans"
        }));
        repl.current = Some(TaskFollower::new("live", false, false, false));
        repl.last_task_text = Some("running task".to_string());

        let rows = repl.task_rows();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].0, "live");
        assert_eq!(rows[0].1, "running");
        assert_eq!(rows[0].3, "running task");
        assert_eq!(rows[1].0, "new");
        assert_eq!(rows[1].1, "failed");
        assert_eq!(rows[1].3, "compare plans");
        assert_eq!(rows[2].0, "old");
        assert_eq!(rows[2].2, "18.4s");
    }

    /// `/result` takes a task id, so an earlier task's payload is reachable from
    /// inside the session.
    #[test]
    fn result_arguments_pick_a_task_and_the_flags() {
        let (named, raw, full) = parse_result_args("5b0c3f2a --json").unwrap();
        assert_eq!(named.as_deref(), Some("5b0c3f2a"));
        assert!(raw);
        assert!(!full);
        assert!(parse_result_args("--full").unwrap().2);
        assert_eq!(parse_result_args("").unwrap().0, None);
        assert!(parse_result_args("--nope").is_err());
    }

    /// A mistyped command names the one that was meant; a random word does not
    /// pretend to know.
    #[test]
    fn a_mistyped_command_gets_the_nearest_one() {
        assert_eq!(suggest_command("stat"), Some("stats"));
        assert_eq!(suggest_command("stats"), Some("stats"));
        assert_eq!(suggest_command("quite"), Some("quit"));
        assert_eq!(suggest_command("summarize the page"), None);
        assert_eq!(suggest_command(""), None);
        assert_eq!(edit_distance("abc", "abc"), 0);
        assert_eq!(edit_distance("abc", "abd"), 1);
        assert_eq!(edit_distance("", "abc"), 3);
    }

    /// One table feeds `/help`, `/help <command>` and Tab completion: it has to be
    /// complete, grouped, and free of duplicates.
    #[test]
    fn the_help_table_is_complete_and_grouped() {
        let mut names: Vec<&str> = SESSION_HELP.iter().map(|(name, _, _)| *name).collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count, "a command is listed twice");

        for (name, group, description) in SESSION_HELP {
            assert!(
                HELP_GROUPS.contains(group),
                "/{name} is in group '{group}', which /help never prints"
            );
            assert!(!description.is_empty(), "/{name} needs a description");
        }
        for expected in [
            "status", "tasks", "result", "history", "approve", "quit",
        ] {
            assert!(
                SESSION_HELP.iter().any(|(name, _, _)| *name == expected),
                "/{expected} is missing from the help table"
            );
        }
    }

    /// Only a coding task can ask for a grant, so a plain browsing session does not
    /// spend a poll per tick asking about one.
    #[test]
    fn access_requests_are_polled_only_for_tasks_that_can_ask() {
        let mut repl = test_repl();
        assert!(!repl.access_may_be_requested());
        repl.access = Some("read".to_string());
        assert!(repl.access_may_be_requested());
        repl.access = None;
        repl.coding = true;
        assert!(repl.access_may_be_requested());
    }

    /// A resumed session submits to the recorded id and says so; `--continue` and
    /// `-s` name different sessions, so the pair is refused.
    #[test]
    fn continue_resumes_the_recorded_session() {
        let recorded = crate::state::InteractiveSessionNote {
            session_id: "interactive-old".to_string(),
            recorded_at: "2026-11-22T00:00:00Z".to_string(),
        };

        // Not asking to continue: the record is ignored.
        assert!(resolve_continued_session(false, None, Some(recorded.clone()))
            .unwrap()
            .is_none());

        // Continuing uses the recorded session …
        let resumed = resolve_continued_session(true, None, Some(recorded.clone()))
            .unwrap()
            .expect("the recorded session");
        assert_eq!(resumed.session_id, "interactive-old");

        // … or starts fresh when nothing was recorded (the caller says so).
        assert!(resolve_continued_session(true, None, None).unwrap().is_none());

        // `--continue` + `-s` contradict each other.
        let error = resolve_continued_session(true, Some("work"), Some(recorded)).unwrap_err();
        assert!(error.contains("--continue"), "{error}");

        // A continued session submits to the recorded id and says so in the banner.
        let client = Client::new();
        let params = serde_json::json!({});
        let repl = Repl::new(&client, "http://127.0.0.1:1", &params, None)
            .with_initial_session(Some("interactive-old".to_string()))
            .with_resumed(Some("2026-11-22T00:00:00Z".to_string()));
        assert_eq!(repl.session_id().as_deref(), Some("interactive-old"));
        assert!(
            repl.banner_lines()[0].contains("· resumed"),
            "{:?}",
            repl.banner_lines()
        );
    }

    #[test]
    fn a_record_age_is_measured_from_its_timestamp() {
        let old = recorded_age("2020-01-01T00:00:00Z").expect("parses");
        assert!(old.num_minutes() >= INTERACTIVE_CONTEXT_TTL_MINUTES);
        assert!(recorded_age("not a timestamp").is_none());

        let fresh = recorded_age(&chrono::Utc::now().to_rfc3339()).expect("parses");
        assert!(fresh.num_minutes() < INTERACTIVE_CONTEXT_TTL_MINUTES);
    }

    /// Without a recorded session the interactive form submits its OWN session id:
    /// the backend's DEFAULT pool is shared with every session-less caller, so an
    /// unnamed `-i` used to inherit (and be inherited by) unrelated tasks.
    #[test]
    fn interactive_session_keeps_the_previous_behaviour_without_state() {
        let client = Client::new();
        let params = serde_json::json!({});
        let anonymous = Repl::new(&client, "http://127.0.0.1:1", &params, None);
        let id = anonymous.session_id().expect("an unnamed -i gets a session id");
        assert!(id.starts_with("interactive-"), "{id}");
        assert_ne!(id, "DEFAULT");
        // Stable for every task of the session (that is what carries the context).
        assert_eq!(anonymous.session_id().as_deref(), Some(id.as_str()));

        let named = Repl::new(&client, "http://127.0.0.1:1", &params, Some("work"));
        assert_eq!(named.session_id().as_deref(), Some("work"));
    }

    #[test]
    fn parse_events_page_reads_the_full_payload() {
        let body = r#"{
            "taskId": "t1",
            "status": "running",
            "done": false,
            "nextSeq": 7,
            "events": [
                {"seq": 6, "type": "tool.call", "epochMillis": 1700000000000, "tool": "coding.read", "arguments": "{\"file\":\"a.kt\"}", "turn": 2},
                {"seq": 7, "type": "tool.result", "epochMillis": 1700000000001, "tool": "coding.read", "ok": true, "durationMs": 12, "text": "ok"}
            ]
        }"#;

        let page = parse_events_page(body).expect("page must parse");
        assert_eq!(page.status, "running");
        assert!(!page.done);
        assert_eq!(page.next_seq, 7);
        assert_eq!(page.events.len(), 2);
        assert_eq!(page.events[0].tool.as_deref(), Some("coding.read"));
        assert_eq!(page.events[0].turn, Some(2));
        assert_eq!(page.events[1].ok, Some(true));
        assert_eq!(page.events[1].duration_ms, Some(12));
    }

    #[test]
    fn parse_events_page_ignores_malformed_entries() {
        let body = r#"{"status":"running","done":false,"nextSeq":2,
            "events":[{"noType":true},{"seq":2,"type":"model.text","text":"hi"}]}"#;
        let page = parse_events_page(body).expect("page must parse");
        assert_eq!(page.events.len(), 1);
        assert_eq!(page.events[0].kind, "model.text");
    }

    #[test]
    fn parse_events_page_keeps_a_zero_cursor_when_empty() {
        let page = parse_events_page(r#"{"status":"running","done":false,"nextSeq":5}"#)
            .expect("page must parse");
        assert_eq!(page.next_seq, 5);
        assert!(page.events.is_empty());
    }

    #[test]
    fn parse_events_page_rejects_non_json() {
        assert!(parse_events_page("<html>oops</html>").is_err());
    }

    // ---- supervision fields (issue #652) ------------------------------------

    #[test]
    fn parse_events_page_reads_the_supervision_payload() {
        // The full decision surface: a call id (pairing), a bounded detail payload (the
        // verdict a supervisor judges), the model version, and the round gauges.
        let body = r#"{
            "taskId": "t1",
            "status": "running",
            "done": false,
            "nextSeq": 43,
            "firstRetainedSeq": 5,
            "dropped": 4,
            "resynced": true,
            "events": [
                {"seq": 42, "type": "verify.verdict", "schemaVersion": 1,
                 "detail": {"passed": false, "module": "browser4-browser",
                            "checks": [{"name": "compile", "ran": true, "ok": false, "exitCode": 1}]}},
                {"seq": 43, "type": "round.start", "turn": 15, "mutations": 7, "readOnlyRounds": 0},
                {"seq": 44, "type": "tool.call", "tool": "coding.read", "callId": "call-7"}
            ]
        }"#;

        let page = parse_events_page(body).expect("page must parse");
        assert_eq!(page.first_retained_seq, 5);
        assert_eq!(page.dropped, 4);
        assert!(page.resynced, "a fallen-behind cursor must be recognisable");

        let verdict = &page.events[0];
        assert_eq!(verdict.schema_version, Some(1));
        let detail = verdict.detail.as_ref().expect("the verdict payload");
        assert_eq!(detail.get("passed").and_then(|v| v.as_bool()), Some(false));
        let checks = detail
            .get("checks")
            .and_then(|v| v.as_array())
            .expect("the check list");
        assert_eq!(
            checks[0].get("name").and_then(|v| v.as_str()),
            Some("compile")
        );

        assert_eq!(page.events[1].mutations, Some(7));
        assert_eq!(page.events[1].read_only_rounds, Some(0));
        assert_eq!(page.events[2].call_id.as_deref(), Some("call-7"));
    }

    #[test]
    fn a_page_without_supervision_fields_stays_honest() {
        // An older backend: no cursor facts, no gauges. Absent is "unknown", and the
        // follower must not read it as "0 files changed, nothing dropped".
        let page = parse_events_page(
            r#"{"status":"running","done":false,"nextSeq":2,
                "events":[{"seq":2,"type":"round.start","turn":1}]}"#,
        )
        .expect("page must parse");

        assert_eq!(page.first_retained_seq, 0);
        assert_eq!(page.dropped, 0);
        assert!(!page.resynced);
        assert_eq!(page.events[0].mutations, None);
        assert_eq!(page.events[0].read_only_rounds, None);
        assert_eq!(page.events[0].detail, None);
    }

    #[test]
    fn ndjson_forwards_the_supervision_fields_unchanged() {
        // `--ndjson` is the machine view: a decision payload, the call pairing key and the
        // progress gauges must survive the trip, or a follower cannot judge the run.
        let page = parse_events_page(
            r#"{"status":"running","done":false,"nextSeq":43,
                "events":[
                  {"seq": 43, "type": "gate.evaluated", "schemaVersion": 1,
                   "detail": {"passed": false, "violations": ["a file git does not show"]}},
                  {"seq": 44, "type": "round.start", "mutations": 3, "readOnlyRounds": 2},
                  {"seq": 45, "type": "tool.result", "tool": "coding.write", "ok": true, "callId": "c9"}
                ]}"#,
        )
        .expect("page must parse");

        let gate = page.events[0].to_json("t1");
        assert_eq!(gate["type"], "gate.evaluated");
        assert_eq!(gate["schemaVersion"], 1);
        assert_eq!(gate["detail"]["passed"], false);
        assert_eq!(gate["detail"]["violations"][0], "a file git does not show");

        let round = page.events[1].to_json("t1");
        assert_eq!(round["mutations"], 3);
        assert_eq!(round["readOnlyRounds"], 2);

        let tool = page.events[2].to_json("t1");
        assert_eq!(tool["callId"], "c9");
    }

    #[test]
    fn the_decision_steps_render_three_human_lines() {
        let mut renderer = Renderer::new(Instant::now(), false, false);

        let mut rejected = event("gate.evaluated");
        rejected.detail = Some(serde_json::json!({
            "passed": false,
            "violations": ["filesChanged lists a file neither git nor the trace shows"],
        }));
        let line = renderer.format(&rejected).expect("a rejection is worth a line");
        assert!(line.contains("gate rejected"), "{line}");
        assert!(line.contains("1 violation(s)"), "{line}");

        // A pass stays silent: the completion line already reports success.
        let mut passed = event("gate.evaluated");
        passed.detail = Some(serde_json::json!({"passed": true, "violations": []}));
        assert_eq!(renderer.format(&passed), None);

        let mut repair = event("repair.round");
        repair.detail = Some(serde_json::json!({
            "round": 1, "maxRounds": 3, "reason": "compile browser4-browser failed (exit 1)",
        }));
        let line = renderer.format(&repair).expect("a repair round is worth a line");
        assert!(line.contains("repair round 1/3"), "{line}");
        assert!(line.contains("compile browser4-browser failed"), "{line}");

        let mut amended = event("finish.amend");
        amended.detail = Some(serde_json::json!({"added": ["ev.js", "run.js"]}));
        let line = renderer.format(&amended).expect("an amendment is worth a line");
        assert!(line.contains("amended"), "{line}");
        assert!(line.contains("+2 file(s)"), "{line}");

        // The permission queue: a run parked on an approval used to look exactly like a slow
        // tool, and the decision only appeared on the next access poll (issue #652, P1-6).
        let mut waiting = event("access.requested");
        waiting.detail = Some(serde_json::json!({
            "requestId": "req-1", "effect": "fs.write", "target": "/etc/hosts",
        }));
        let line = renderer.format(&waiting).expect("a pending approval is worth a line");
        assert!(line.contains("waiting for approval"), "{line}");
        assert!(line.contains("fs.write /etc/hosts"), "{line}");
        assert!(line.contains("/approve req-1"), "the line must name the way out: {line}");

        let mut denied = event("access.resolved");
        denied.detail = Some(serde_json::json!({
            "requestId": "req-1", "decision": "denied", "reason": "credential locations are never approved",
        }));
        let line = renderer.format(&denied).expect("a decision is worth a line");
        assert!(line.contains("access denied: req-1"), "{line}");
        assert!(line.contains("never approved"), "{line}");

        // Which browser this task drives: the decision the browser commands below depend on,
        // recorded when `b4.selectChannel` opens the gate.
        let mut channel = event("browser.channel.selected");
        channel.detail = Some(serde_json::json!({
            "policyVersion": "1.0",
            "action": "attach",
            "target": "cdp:9222",
            "command": "attach --cdp 9222",
            "reason": "a dedicated Chrome already holds the login",
        }));
        let line = renderer.format(&channel).expect("a channel selection is worth a line");
        assert!(line.contains("browser channel: attach cdp:9222"), "{line}");
        assert!(line.contains("already holds the login"), "{line}");

        // `reuse` binds nothing, so the line names no target.
        let mut reuse = event("browser.channel.selected");
        reuse.detail = Some(serde_json::json!({"action": "reuse", "reason": "no browser needed"}));
        let line = renderer.format(&reuse).expect("a reuse decision is worth a line");
        assert!(line.contains("browser channel: reuse"), "{line}");
        assert!(!line.contains("cdp:"), "{line}");
    }

    #[test]
    fn parse_status_progress_prefers_the_shared_envelope() {
        let progress = parse_status_progress(
            r#"{"status":"done","statusCode":200,"message":"finished","processed":12}"#,
        );
        assert!(progress.done);
        assert_eq!(progress.word, "done");
        assert_eq!(progress.message.as_deref(), Some("finished"));
        assert_eq!(progress.tools, 12);
    }

    #[test]
    fn parse_status_progress_maps_legacy_process_state() {
        let progress = parse_status_progress(r#"{"processState":"in_progress","message":"working"}"#);
        assert!(!progress.done);
        assert_eq!(progress.word, "running");
        assert_eq!(progress.message.as_deref(), Some("working"));
    }

    #[test]
    fn parse_status_progress_reports_error_as_the_message() {
        let progress =
            parse_status_progress(r#"{"status":"failed","error":"no LLM configured","isDone":true}"#);
        assert!(progress.done);
        assert_eq!(progress.word, "failed");
        assert_eq!(progress.message.as_deref(), Some("no LLM configured"));
    }

    #[test]
    fn parse_status_progress_carries_failure_semantics() {
        let progress = parse_status_progress(
            r#"{"status":"failed","statusCode":417,"error":"budget exceeded","errorCode":"TOKEN_BUDGET","resumable":true}"#,
        );
        assert_eq!(progress.message.as_deref(), Some("budget exceeded"));
        assert_eq!(progress.error_code.as_deref(), Some("TOKEN_BUDGET"));
        assert_eq!(progress.resumable, Some(true));
    }

    #[test]
    fn terminal_failure_event_carries_the_machine_fields() {
        let progress = StatusProgress {
            error_code: Some("TOKEN_BUDGET".to_string()),
            resumable: Some(true),
            ..Default::default()
        };

        let event = terminal_failure_event("task-1", "failed", Some(&progress), "budget exceeded");

        assert_eq!(event["type"], "task.failed");
        assert_eq!(event["status"], "failed");
        assert_eq!(event["message"], "budget exceeded");
        assert_eq!(event["errorCode"], "TOKEN_BUDGET");
        assert_eq!(event["resumable"], true);
    }

    #[test]
    fn terminal_failure_event_omits_unknown_machine_fields() {
        let event = terminal_failure_event("task-1", "failed", None, "the task reported failure");

        assert_eq!(event["type"], "task.failed");
        assert!(event.get("errorCode").is_none());
        assert!(event.get("resumable").is_none());
    }

    #[test]
    fn renderer_formats_tool_calls_with_index_and_arguments() {
        let mut renderer = Renderer::new(Instant::now(), false, false);
        let mut call = event("tool.call");
        call.tool = Some("coding.read".to_string());
        call.arguments = Some(r#"{"file":"a.kt"}"#.to_string());

        let line = renderer.format(&call).expect("tool.call renders");
        assert!(line.contains("#1"), "{line}");
        assert!(line.contains("coding.read"), "{line}");
        assert!(line.contains(r#"(file="a.kt")"#), "{line}");
    }

    /// Two calls of the same tool must be distinguishable by their results, and a
    /// fast success that prints nothing must not shift the numbering (P0-2).
    #[test]
    fn renderer_pairs_results_with_the_call_index() {
        let mut renderer = Renderer::new(Instant::now(), false, false);

        let mut first = event("tool.call");
        first.tool = Some("b4.run".to_string());
        first.arguments = Some(r#"{"args":"goto https://example.com"}"#.to_string());
        let call_line = renderer.format(&first).expect("tool.call renders");
        assert!(call_line.contains("#1 b4.run(args=\"goto https://example.com\")"), "{call_line}");

        // Fast success: no line, but it still frees call #1.
        let mut fast = event("tool.result");
        fast.tool = Some("b4.run".to_string());
        fast.ok = Some(true);
        fast.duration_ms = Some(40);
        assert!(renderer.format(&fast).is_none());

        let mut second = event("tool.call");
        second.tool = Some("b4.run".to_string());
        second.arguments = Some(r##"{"selector":"#accept"}"##.to_string());
        assert!(renderer.format(&second).is_some());

        let mut failed = event("tool.result");
        failed.tool = Some("b4.run".to_string());
        failed.ok = Some(false);
        failed.duration_ms = Some(120);
        failed.text = Some("no element matched selector '#accept'".to_string());
        let line = renderer.format(&failed).expect("failure renders");
        assert!(
            line.contains("↳ #2 b4.run failed after 120ms"),
            "the second call's failure must be #2, not #1: {line}"
        );
        assert!(renderer.pending_calls.is_empty(), "queue drained");
    }

    /// A result whose call this session never saw (following from the middle of a
    /// run) renders without a made-up index.
    #[test]
    fn renderer_result_without_a_recorded_call_has_no_index() {
        let mut renderer = Renderer::new(Instant::now(), false, false);
        let mut slow = event("tool.result");
        slow.tool = Some("b4.run".to_string());
        slow.ok = Some(true);
        slow.duration_ms = Some(3_500);

        let line = renderer.format(&slow).expect("slow tool renders");
        assert!(line.contains("↳ b4.run ok in 3.5s"), "{line}");
        assert!(!line.contains('#'), "no invented call index: {line}");
    }

    #[test]
    fn renderer_skips_round_markers_and_fast_successes() {
        let mut renderer = Renderer::new(Instant::now(), false, false);
        assert!(renderer.format(&event("round.start")).is_none());

        let mut result = event("tool.result");
        result.tool = Some("coding.read".to_string());
        result.ok = Some(true);
        result.duration_ms = Some(50);
        assert!(renderer.format(&result).is_none());
    }

    /// A line typed just before the task ended was never delivered; the CLI had
    /// already answered "steering queued", so the follower has to say so instead of
    /// leaving the user to believe the agent read it.
    #[test]
    fn renderer_reports_steering_that_arrived_too_late() {
        let mut renderer = Renderer::new(Instant::now(), false, false);
        renderer.width = 200;
        let mut late = event("steering.undelivered");
        late.text = Some("no, use CSV not XLSX".to_string());

        let line = renderer.format(&late).expect("undelivered steering renders");
        assert!(line.contains("steering not delivered"), "{line}");
        assert!(line.contains("no, use CSV not XLSX"), "{line}");
        // Not the delivered marker: `steer` means the model actually saw it.
        assert!(!line.contains("steering delivered"), "{line}");
    }

    /// Follow-ups are a different delivery point from steering (stop point vs next
    /// model round), so the live view must label them differently.
    #[test]
    fn renderer_distinguishes_follow_ups_from_steering() {
        let mut renderer = Renderer::new(Instant::now(), false, false);
        renderer.width = 200;

        let mut delivered = event("follow_up");
        delivered.text = Some("also fetch the enterprise page".to_string());
        let line = renderer.format(&delivered).expect("delivered follow-up renders");
        assert!(line.contains("follow-up delivered"), "{line}");
        assert!(!line.contains("steering"), "{line}");

        let mut late = event("follow_up.undelivered");
        late.text = Some("also fetch the enterprise page".to_string());
        let line = renderer.format(&late).expect("undelivered follow-up renders");
        assert!(line.contains("follow-up not delivered"), "{line}");
    }

    /// P1-1/P1-2: prose wraps under its marker, and the emoji that is a tofu box
    /// on conhost is gone.
    #[test]
    fn renderer_wraps_model_text_under_its_marker() {
        let mut renderer = Renderer::new(Instant::now(), false, false);
        renderer.width = 60;
        let mut text = event("model.text");
        text.text = Some(
            "The page has a cookie banner; I'll dismiss it first so the pricing grid is readable."
                .to_string(),
        );

        let line = renderer.format(&text).expect("model text renders");
        assert!(!line.contains('💭'), "no tofu-box emoji: {line:?}");
        let lines: Vec<&str> = line.split('\n').collect();
        assert!(lines.len() > 1, "long prose must wrap: {line:?}");
        assert!(lines[0].contains("⋯"), "{lines:?}");
        for line in &lines {
            assert!(line.chars().count() <= 60, "line too wide: {line:?}");
        }
        // Continuation starts under the text, not back at column 0.
        assert!(lines[1].starts_with(&" ".repeat(12)), "{lines:?}");
    }

    /// The painted time prefix carries ANSI bytes that occupy no column; the
    /// indent must not count them.
    #[test]
    fn a_painted_time_prefix_does_not_indent_the_continuation() {
        let mut renderer = Renderer::new(Instant::now(), true, false);
        renderer.width = 60;
        let mut text = event("model.text");
        text.text = Some("word ".repeat(40));

        let line = renderer.format(&text).expect("model text renders");
        let continuation = line.split('\n').nth(1).expect("prose wraps");
        assert!(
            continuation.starts_with(&" ".repeat(12)),
            "continuation must start under the marker: {continuation:?}"
        );
    }

    #[test]
    fn wrap_with_gutter_keeps_multibyte_text_intact() {
        let text = "这是一段很长的中文摘要，用来验证换行不会破坏多字节字符。".repeat(3);
        let lines = wrap_with_gutter(&text, "[00:01]   ⋯ ", 40);

        assert!(lines.len() > 1, "{lines:?}");
        for line in &lines {
            assert!(line.chars().count() <= 40, "line too wide: {line:?}");
        }
        assert!(lines.iter().any(|line| line.contains("多字节")), "{lines:?}");
    }

    /// A structured line stays one line: it is what people grep and copy.
    #[test]
    fn renderer_keeps_structured_lines_on_one_line() {
        let mut renderer = Renderer::new(Instant::now(), false, false);
        renderer.width = 40;
        let mut call = event("tool.call");
        call.tool = Some("b4.run".to_string());
        call.arguments =
            Some(r#"{"args":"goto https://example.com/a/very/long/path"}"#.to_string());

        let line = renderer.format(&call).expect("tool.call renders");
        assert!(!line.contains('\n'), "a tool line stays greppable: {line:?}");
    }

    #[test]
    fn display_width_ignores_ansi_painting() {
        assert_eq!(display_width("[00:05]   ⋯ "), 12);
        assert_eq!(display_width("\x1b[2m[00:05]\x1b[0m   ⋯ "), 12);
    }

    #[test]
    fn renderer_reports_slow_and_failed_tools() {
        let mut renderer = Renderer::new(Instant::now(), false, false);

        let mut slow = event("tool.result");
        slow.tool = Some("b4.run".to_string());
        slow.ok = Some(true);
        slow.duration_ms = Some(3_500);
        let line = renderer.format(&slow).expect("slow tool renders");
        assert!(line.contains("ok in 3.5s"), "{line}");

        let mut failed = event("tool.result");
        failed.tool = Some("coding.shell".to_string());
        failed.ok = Some(false);
        failed.duration_ms = Some(120);
        failed.text = Some("[fail] exit code 1".to_string());
        let line = renderer.format(&failed).expect("failure renders");
        assert!(line.contains("failed after 120ms"), "{line}");
        assert!(line.contains("exit code 1"), "{line}");
    }

    #[test]
    fn renderer_never_emits_ansi_escape_codes_without_a_terminal() {
        let mut renderer = Renderer::new(Instant::now(), false, false);
        let mut call = event("tool.call");
        call.tool = Some("coding.read".to_string());
        let line = renderer.format(&call).expect("tool.call renders");
        assert!(!line.contains('\x1b'), "unexpected ANSI in {line:?}");
    }

    #[test]
    fn truncate_keeps_multibyte_characters_intact() {
        assert_eq!(truncate("abcdef", 3), "abc…");
        assert_eq!(truncate("中文测试", 2), "中文…");
        assert_eq!(truncate("abc", 10), "abc");
    }

    #[test]
    fn pending_summary_lists_each_pending_request() {
        let view = serde_json::json!({
            "taskId": "task-1",
            "state": "pending",
            "pending": [
                {"requestId": "req-1", "effect": "fs.write", "target": "src/generated", "reason": "need to write generated code"},
                {"requestId": "req-2", "effect": "fs.exec", "target": "cargo build"}
            ],
            "grants": [{"id": "op-req-9", "effects": ["fs.exec"], "expiresAt": "task-end"}],
        });

        let lines = pending_access_lines("task-1", &view, true);
        assert_eq!(
            lines[0], "⚠ task task-1 has 2 pending access request(s):",
            "the operator must be told how many are waiting"
        );
        assert_eq!(
            lines[1], "  req-1 · fs.write src/generated — /approve req-1 · /deny req-1",
            "a live session answers with /approve"
        );
        assert!(lines[2].starts_with("  req-2 · fs.exec cargo build — /approve req-2"));

        // A session that is leaving can only name the REST call.
        let leaving = pending_access_lines("task-1", &view, false);
        assert!(
            leaving[1].contains("POST /api/agent/task-1/access/req-1/approve"),
            "{:?}",
            leaving
        );
    }

    #[test]
    fn pending_summary_is_silent_when_nothing_is_pending() {
        let idle = serde_json::json!({"taskId": "task-1", "state": "idle", "pending": [], "grants": []});
        assert!(pending_access_lines("task-1", &idle, true).is_empty());

        // A view without the field at all (an older backend's envelope) is
        // equally silent.
        let bare = serde_json::json!({"taskId": "task-1", "state": "idle"});
        assert!(pending_access_lines("task-1", &bare, true).is_empty());
    }

    #[test]
    fn format_elapsed_is_minutes_and_seconds() {
        assert_eq!(format_elapsed(Duration::from_secs(7)), "00:07");
        assert_eq!(format_elapsed(Duration::from_secs(75)), "01:15");
        assert_eq!(format_elapsed(Duration::from_secs(3_600)), "60:00");
    }

    #[test]
    fn task_event_to_json_omits_absent_fields() {
        let mut call = event("tool.call");
        call.tool = Some("coding.read".to_string());
        call.seq = 9;
        let json = call.to_json("t1");
        assert_eq!(json["taskId"], "t1");
        assert_eq!(json["seq"], 9);
        assert_eq!(json["tool"], "coding.read");
        assert!(json.get("ok").is_none());
        assert!(json.get("durationMs").is_none());
    }

    #[test]
    fn repl_session_rotates_only_after_new() {
        let client = Client::builder().build().expect("client");
        let params = json!({});
        let mut repl = Repl::new(&client, "http://localhost:1", &params, Some("work"));
        assert_eq!(repl.session_id().as_deref(), Some("work"));

        repl.new_session();
        assert_eq!(repl.session_id().as_deref(), Some("work-1"));

        let mut unnamed = Repl::new(&client, "http://localhost:1", &params, None);
        let base = unnamed.session_id().expect("an unnamed -i gets a session id");
        assert!(base.starts_with("interactive-"), "{base}");
        unnamed.new_session();
        assert_eq!(unnamed.session_id(), Some(format!("{base}-1")));
    }

    #[test]
    fn repl_payload_honors_the_live_knobs() {
        let client = Client::builder().build().expect("client");
        let params = json!({"engine": "cli", "noopLimit": 5, "coding": true});
        let mut repl = Repl::new(&client, "http://localhost:1", &params, Some("work"));

        let payload = repl.payload();
        assert_eq!(payload["engine"], "cli");
        assert_eq!(payload["noopLimit"], 5);
        assert_eq!(payload["coding"], true);
        assert_eq!(payload["sessionId"], "work");
        assert!(
            payload.get("interactive").is_none(),
            "the interactive flag is CLI-side and must not leak into command_run"
        );

        repl.set_coding("off");
        repl.set_noop_limit("");
        let payload = repl.payload();
        assert!(payload.get("coding").is_none());
        assert!(payload.get("noopLimit").is_none());
    }

    /// `/rewind <task-id>` arms exactly one task: the payload carries it, a resume
    /// payload never does, and `off` clears it again.
    #[test]
    fn rewind_arms_only_the_next_task_payload() {
        let client = Client::new();
        let params = serde_json::json!({});
        let mut repl = Repl::new(&client, "http://127.0.0.1:1", &params, Some("work"));
        assert!(repl.payload().get("rewindTaskId").is_none());

        repl.set_rewind("task-42");
        assert_eq!(repl.payload()["rewindTaskId"], "task-42");
        // Resume and rewind are different continuation mechanisms; the backend rejects
        // the combination, so a resume payload must never carry an armed rewind.
        assert!(repl.resume_payload("task-7", None).get("rewindTaskId").is_none());

        repl.set_rewind("off");
        assert!(repl.payload().get("rewindTaskId").is_none());
    }

    #[test]
    fn repl_slash_commands_that_change_state_do_not_touch_the_backend() {
        let client = Client::builder().build().expect("client");
        let params = json!({});
        let mut repl = Repl::new(&client, "http://localhost:1", &params, None);

        repl.set_noop_limit("8");
        assert_eq!(repl.noop_limit, Some(8));
        repl.set_noop_limit("nope");
        assert_eq!(
            repl.noop_limit,
            Some(8),
            "an invalid value must not reset the limit"
        );
        repl.set_noop_limit("");
        assert_eq!(repl.noop_limit, None);
    }

    #[test]
    fn format_tool_arguments_collapses_empty_objects() {
        assert_eq!(format_tool_arguments("{}"), "");
        assert_eq!(format_tool_arguments("  "), "");
        assert_eq!(format_tool_arguments(r#"{"a":1}"#), r#"({"a":1})"#);
    }

    /// P0-3: the selector/url/args out of the JSON, so a call line can be read
    /// without parsing it.
    #[test]
    fn format_tool_arguments_shows_the_keys_a_reader_can_act_on() {
        assert_eq!(
            format_tool_arguments(r#"{"args":"goto https://example.com/pricing"}"#),
            r#"(args="goto https://example.com/pricing")"#
        );
        assert_eq!(
            format_tool_arguments(r##"{"selector":"#accept","index":0}"##),
            r##"(selector="#accept", +1)"##
        );
        // Whitelist order, not JSON order: the selector leads even when it comes last.
        assert_eq!(
            format_tool_arguments(r##"{"index":0,"text":"hi","selector":"#email"}"##),
            r##"(selector="#email", text="hi", +1)"##
        );
        // At most three pairs, then a count of everything that was not shown.
        assert_eq!(
            format_tool_arguments(r#"{"selector":"s","url":"u","text":"t","path":"p","sql":"q"}"#),
            r#"(selector="s", url="u", path="p", +2)"#
        );
        // A long value is clipped; an inner quote becomes an apostrophe so the
        // value cannot appear to end early.
        let long = format_tool_arguments(&format!(
            r#"{{"text":"oh \"no\" {}"}}"#,
            "x".repeat(200)
        ));
        assert!(long.len() < 100, "{long}");
        assert!(long.contains("oh 'no'"), "{long}");
    }

    // ---- run statistics (`/stats`) -----------------------------------------

    fn stats_event(kind: &str, tool: Option<&str>, ok: Option<bool>) -> TaskEvent {
        TaskEvent {
            seq: 1,
            kind: kind.to_string(),
            tool: tool.map(str::to_string),
            ok,
            ..Default::default()
        }
    }

    fn a_served_stats_report() -> TaskStatsReport {
        TaskStatsReport {
            task_id: "t1".to_string(),
            status: "done".to_string(),
            is_done: true,
            elapsed_ms: Some(41_300),
            stats: RunStats {
                rounds: 3,
                model_requests: 11,
                tool_calls: 39,
                tool_failures: 2,
                steer_messages: 1,
                input_tokens: 48_231,
                output_tokens: 6_120,
                total_tokens: 54_351,
                cached_input_tokens: 38_585,
                cache_write_input_tokens: 120,
                cache_reported: true,
                events: 132,
                dropped_events: 0,
                tool_counts: vec![
                    ("b4.run".to_string(), 12),
                    ("browser_snapshot".to_string(), 8),
                ],
            },
            local: false,
            // Served by the backend: 4 mutations, no read-only streak.
            mutations: Some(4),
            read_only_rounds: Some(0),
        }
    }

    // ---- the terminal line (`-i` / `--follow` / `--wait`) -------------------

    #[test]
    fn the_terminal_line_is_the_same_in_every_mode() {
        let elapsed = Duration::from_millis(18_400);

        assert_eq!(
            terminal_status_line(TerminalStatus::Completed, elapsed, "task-1", "", None),
            "✔ Agent completed in 18.4s · task-1"
        );
        assert_eq!(
            terminal_status_line(TerminalStatus::Failed, elapsed, "task-1", "", Some("boom")),
            "✖ failed · task-1 · 18.4s — boom"
        );
        assert_eq!(
            terminal_status_line(
                TerminalStatus::Cancelled,
                elapsed,
                "task-1",
                "39 tool(s)",
                None
            ),
            "⏹ cancelled · task-1 · 18.4s · 39 tool(s)"
        );
    }

    #[test]
    fn the_terminal_line_carries_the_cost_chain_when_it_is_known() {
        let cost = format_run_cost(&a_served_stats_report().stats);
        assert_eq!(cost, "3 round(s) · 39 tool(s) · 54.4k tokens · cache 80%");

        // Long runs read as `3m12s`, not `192.0s`.
        assert_eq!(
            terminal_status_line(
                TerminalStatus::Completed,
                Duration::from_millis(192_000),
                "task-1",
                &cost,
                None
            ),
            "✔ Agent completed in 3m12s · task-1 · 3 round(s) · 39 tool(s) · 54.4k tokens · cache 80%"
        );
    }

    #[test]
    fn the_cost_chain_omits_parts_it_does_not_know() {
        assert_eq!(
            format_run_cost(&RunStats::default()),
            "",
            "an unobserved run must not claim 0 rounds and 0 tokens"
        );
        assert_eq!(
            format_run_cost(&RunStats {
                tool_calls: 7,
                ..Default::default()
            }),
            "7 tool(s)"
        );
        // A provider that sends no usage block: the calls happened, the tokens are
        // unknown — not zero.
        assert_eq!(
            format_run_cost(&RunStats {
                model_requests: 2,
                tool_calls: 1,
                ..Default::default()
            }),
            "1 tool(s)"
        );

        // A known token count with an unreported cache prints no cache part: an
        // unknown cache must not read as 0%.
        assert_eq!(
            format_run_cost(&RunStats {
                input_tokens: 1_000,
                output_tokens: 100,
                total_tokens: 1_100,
                ..Default::default()
            }),
            "1,100 tokens"
        );

        let bare = terminal_status_line(
            TerminalStatus::Completed,
            Duration::from_millis(850),
            "t",
            "",
            None,
        );
        assert_eq!(bare, "✔ Agent completed in 0.8s · t");
        assert!(!bare.ends_with('·'), "no dangling separator: {bare}");
    }

    #[test]
    fn a_terminal_line_without_a_reason_has_no_dangling_dash() {
        let line = terminal_status_line(
            TerminalStatus::Failed,
            Duration::from_millis(3_200),
            "task-1",
            "",
            Some("   "),
        );
        assert_eq!(line, "✖ failed · task-1 · 3.2s");
        assert!(!line.contains('—'), "{line}");
    }

    // ---- liveness heartbeat (P1-3) ------------------------------------------

    #[test]
    fn heartbeat_waits_for_silence_then_throttles() {
        // Nothing while steps keep coming.
        assert!(!heartbeat_due(Duration::from_secs(5), None));
        assert!(!heartbeat_due(Duration::from_secs(29), None));
        // First silence: one line.
        assert!(heartbeat_due(Duration::from_secs(30), None));
        // The next one waits for the interval, not for every tick.
        assert!(!heartbeat_due(
            Duration::from_secs(45),
            Some(Duration::from_secs(15))
        ));
        assert!(heartbeat_due(
            Duration::from_secs(61),
            Some(Duration::from_secs(31))
        ));
    }

    #[test]
    fn the_heartbeat_line_names_the_steps_and_the_silence() {
        assert_eq!(
            heartbeat_line("[02:39]", 5, Duration::from_secs(30)),
            "[02:39]   ⋯ still running · 5 step(s) · 30s since the last step"
        );
        // Long silences read as durations, not as a large count of seconds.
        assert_eq!(format_silence(Duration::from_secs(30)), "30s");
        assert_eq!(format_silence(Duration::from_secs(155)), "2m35s");
    }

    #[test]
    fn heartbeats_are_off_in_machine_and_piped_modes() {
        // Piped output: no terminal, no heartbeat (tests and CI stay quiet).
        assert!(!TaskFollower::new("t", false, false, false).heartbeats_enabled());
        // `--ndjson` is a machine stream even on a terminal.
        assert!(!TaskFollower::new("t", true, true, false).heartbeats_enabled());
        // A watched session on a terminal.
        assert!(TaskFollower::new("t", false, true, false).heartbeats_enabled());
    }

    /// A new step ends the silence window, so the next heartbeat starts over.
    #[test]
    fn a_step_resets_the_heartbeat_window() {
        let mut follower = TaskFollower::new("t", false, true, false);
        follower.last_heartbeat_at = Some(Instant::now());
        follower.emit(&event("run.usage"));
        assert!(
            follower.last_heartbeat_at.is_none(),
            "a step must clear the window"
        );
    }

    // ---- failure and status lines (P1-5 / P1-9) -----------------------------

    #[test]
    fn failure_detail_leads_with_the_machine_code() {
        let both = StatusProgress {
            word: "failed".to_string(),
            message: Some("editing /etc/hosts is refused".to_string()),
            error_code: Some("ACCESS_DENIED".to_string()),
            ..Default::default()
        };
        assert_eq!(
            failure_detail(Some(&both)).as_deref(),
            Some("access_denied: editing /etc/hosts is refused")
        );

        let code_only = StatusProgress {
            word: "failed".to_string(),
            error_code: Some("TOKEN_BUDGET".to_string()),
            ..Default::default()
        };
        assert_eq!(
            failure_detail(Some(&code_only)).as_deref(),
            Some("token_budget")
        );

        let reason_only = StatusProgress {
            word: "failed".to_string(),
            message: Some("the page was blocked".to_string()),
            ..Default::default()
        };
        assert_eq!(
            failure_detail(Some(&reason_only)).as_deref(),
            Some("the page was blocked")
        );

        assert_eq!(failure_detail(None), None);
        let blank = StatusProgress {
            word: "failed".to_string(),
            message: Some("   ".to_string()),
            error_code: Some("  ".to_string()),
            ..Default::default()
        };
        assert_eq!(failure_detail(Some(&blank)), None);
    }

    #[test]
    fn the_resume_hint_waits_for_the_backend_to_say_it_can_continue() {
        let resumable = StatusProgress {
            word: "failed".to_string(),
            resumable: Some(true),
            ..Default::default()
        };
        assert_eq!(
            resume_hint_line("5b0c3f2a", Some(&resumable)).as_deref(),
            Some("    resume: agent run --resume 5b0c3f2a · /status for the envelope")
        );

        let not_resumable = StatusProgress {
            word: "failed".to_string(),
            resumable: Some(false),
            ..Default::default()
        };
        assert_eq!(resume_hint_line("5b0c3f2a", Some(&not_resumable)), None);
        assert_eq!(resume_hint_line("5b0c3f2a", None), None);
    }

    #[test]
    fn resume_hint_adds_a_doubled_budget_for_a_budget_abort() {
        let budget_abort = StatusProgress {
            word: "failed".to_string(),
            error_code: Some("TOKEN_BUDGET".to_string()),
            resumable: Some(true),
            effective_budget: Some(5_000_000),
            ..Default::default()
        };
        assert_eq!(
            resume_hint_line("5b0c3f2a", Some(&budget_abort)).as_deref(),
            Some(
                "    resume: agent run --resume 5b0c3f2a --token-budget 10000000 · /status for the envelope"
            )
        );

        // Doubling a cap that was not the failure reason would only confuse.
        let noop_abort = StatusProgress {
            word: "failed".to_string(),
            error_code: Some("NOOP_LIMIT".to_string()),
            resumable: Some(true),
            effective_budget: Some(5_000_000),
            ..Default::default()
        };
        assert_eq!(
            resume_hint_line("5b0c3f2a", Some(&noop_abort)).as_deref(),
            Some("    resume: agent run --resume 5b0c3f2a · /status for the envelope")
        );
    }

    #[test]
    fn parse_status_progress_reads_the_effective_budget() {
        let progress = parse_status_progress(
            r#"{"status":"failed","errorCode":"TOKEN_BUDGET","resumable":true,"effectiveTokenBudget":5000000}"#,
        );
        assert_eq!(progress.effective_budget, Some(5_000_000));

        // The legacy nested shape still counts.
        let nested = parse_status_progress(
            r#"{"status":"failed","details":{"effectiveTokenBudget":2000000}}"#,
        );
        assert_eq!(nested.effective_budget, Some(2_000_000));
        assert_eq!(
            parse_status_progress(r#"{"status":"running"}"#).effective_budget,
            None
        );
    }

    // ---- next actions after a task ends -------------------------------------

    fn outcome(status: &str) -> TaskOutcome {
        TaskOutcome {
            status: status.to_string(),
            ..TaskOutcome::default()
        }
    }

    #[test]
    fn a_budget_abort_offers_continue_with_a_doubled_budget() {
        let mut outcome = outcome("failed");
        outcome.error_code = Some("TOKEN_BUDGET".to_string());
        outcome.resumable = true;
        outcome.budget = Some(5_000_000);
        outcome.digest.summary = Some("Token budget exceeded".to_string());

        let actions = next_actions(&outcome);

        assert_eq!(actions[0].command, "/resume --budget 10000000");
        assert!(actions[0].label.contains("10.00M"), "{:?}", actions[0]);
        // The second slot is the human question the abort raises, not a command.
        assert_eq!(actions[1].label, "find out why it failed");
        assert!(
            actions[1].command.starts_with("Investigate why the previous task failed"),
            "{:?}",
            actions[1]
        );
        assert!(actions.iter().all(|action| action.command != "/stats"));
    }

    #[test]
    fn a_budget_abort_without_a_known_cap_still_offers_continue() {
        let mut outcome = outcome("failed");
        outcome.error_code = Some("TOKEN_BUDGET".to_string());
        outcome.resumable = false;

        let actions = next_actions(&outcome);

        assert_eq!(actions[0].command, "/resume");
        assert_eq!(actions[0].label, "continue this task");
    }

    /// The whole point of the block: after a coding task that changed files, the
    /// three offers are the next *tasks*, not the CLI's own commands.
    #[test]
    fn a_finished_coding_task_predicts_review_tests_and_commit() {
        let mut outcome = outcome("done");
        outcome.coding = true;
        outcome.task = Some("fix the failing build".to_string());
        outcome.digest.files = vec![
            "browser4-rest/src/main/kotlin/A.kt".to_string(),
            "browser4-rest/src/test/kotlin/B.kt".to_string(),
        ];

        let actions = next_actions(&outcome);
        let labels: Vec<&str> = actions.iter().map(|a| a.label.as_str()).collect();

        assert_eq!(actions.len(), 3, "{actions:?}");
        assert_eq!(labels[0], "review the 2 changed file(s)");
        assert_eq!(labels[1], "run the browser4-rest tests");
        assert_eq!(labels[2], "commit the change");
        // Every offer is a task the REPL can start, and each one names the work.
        for action in &actions {
            assert!(!action.command.starts_with('/'), "{action:?}");
        }
        assert!(
            actions[0].command.contains("browser4-rest/src/main/kotlin/A.kt"),
            "{:?}",
            actions[0]
        );
        assert!(
            actions[1].command.contains("browser4-rest"),
            "{:?}",
            actions[1]
        );
    }

    /// The model's own completion report is the best predictor: it just did the
    /// work. Its suggestions lead, and a deterministic one that says the same
    /// thing is dropped instead of filling a second slot.
    #[test]
    fn the_models_own_suggestions_lead_and_duplicates_are_dropped() {
        let mut outcome = outcome("done");
        outcome.coding = true;
        outcome.digest.files = vec!["browser4-rest/src/main/kotlin/A.kt".to_string()];
        outcome.digest.next_suggestions = vec![
            "Add a regression test for the budget accounting".to_string(),
            "commit the change".to_string(),
        ];

        let actions = next_actions(&outcome);

        assert_eq!(
            actions[0].command,
            "Add a regression test for the budget accounting"
        );
        assert_eq!(actions[1].command, "commit the change");
        assert_eq!(
            actions
                .iter()
                .filter(|action| action.command.eq_ignore_ascii_case("commit the change"))
                .count(),
            1,
            "the deterministic commit offer must not repeat the model's: {actions:?}"
        );
        assert_eq!(actions.len(), 3, "{actions:?}");
    }

    #[test]
    fn an_open_problem_is_offered_before_the_generic_review() {
        let mut outcome = outcome("done");
        outcome.coding = true;
        outcome.digest.problems = vec!["the CI gate was not run".to_string()];
        outcome.digest.files = vec!["browser4-rest/src/main/kotlin/A.kt".to_string()];

        let actions = next_actions(&outcome);

        assert_eq!(actions[0].label, "fix what it left open: the CI gate was not run");
        assert!(
            actions[0].command.contains("the CI gate was not run"),
            "{:?}",
            actions[0]
        );
    }

    #[test]
    fn a_browsing_task_offers_to_dig_into_its_findings() {
        let mut outcome = outcome("done");
        outcome.digest.findings = vec![
            "Born 31 January 1956 in The Hague".to_string(),
            "Wrote the Python language".to_string(),
        ];

        let actions = next_actions(&outcome);

        assert_eq!(actions[0].label, "dig into: Born 31 January 1956 in The Hague");
        assert!(
            actions[0].command.contains("Born 31 January 1956 in The Hague"),
            "{:?}",
            actions[0]
        );
        assert_eq!(actions[1].label, "save the result to a file");
        assert_eq!(actions[2].label, "check the other 1 finding(s)");
    }

    #[test]
    fn a_non_resumable_failure_offers_no_continue_but_does_offer_a_retry() {
        let mut outcome = outcome("failed");
        outcome.error_code = Some("INFRASTRUCTURE".to_string());
        outcome.task = Some("extract the pricing table".to_string());

        let actions = next_actions(&outcome);
        let labels: Vec<&str> = actions.iter().map(|a| a.label.as_str()).collect();

        assert!(
            actions.iter().all(|action| !action.command.starts_with("/resume")),
            "a non-resumable failure must not offer continue: {actions:?}"
        );
        assert_eq!(labels, vec!["find out why it failed", "try the same task again"]);
        assert_eq!(actions[1].command, "extract the pricing table");
    }

    /// A resumed/cancelled run can still have produced files: offering "continue"
    /// alone would hide the artifacts the user already paid for.
    #[test]
    fn a_cancelled_run_offers_continue_and_a_review_of_what_it_produced() {
        let mut outcome = outcome("cancelled");
        outcome.resumable = true;
        outcome.budget = Some(5_000_000);
        outcome.coding = true;
        outcome.digest.files = vec!["browser4-rest/src/main/kotlin/A.kt".to_string()];

        let actions = next_actions(&outcome);

        assert_eq!(actions[0].command, "/resume --budget 10000000");
        assert_eq!(actions[1].label, "review the 1 changed file(s)");
        assert_eq!(actions[2].label, "run the browser4-rest tests");
    }

    /// A failed browsing run has no result to save: the "save it to a file" offer
    /// must not appear where it would point at nothing.
    #[test]
    fn a_failed_run_is_not_offered_a_result_to_save() {
        let mut outcome = outcome("failed");
        outcome.error_code = Some("NOOP_LIMIT".to_string());
        outcome.resumable = true;

        let actions = next_actions(&outcome);

        assert!(
            !actions
                .iter()
                .any(|action| action.label.contains("save the result")),
            "{actions:?}"
        );
    }

    /// The block shows intents only: the commands behind them are the CLI's
    /// business, and printing them was exactly the "three internal commands"
    /// problem this replaced.
    #[test]
    fn the_block_shows_intents_not_commands() {
        let mut outcome = outcome("failed");
        outcome.error_code = Some("TOKEN_BUDGET".to_string());
        outcome.resumable = true;
        outcome.budget = Some(5_000_000);
        outcome.coding = true;
        outcome.digest.files = vec!["browser4-rest/src/main/kotlin/A.kt".to_string()];

        let lines = format_next_actions(&next_actions(&outcome));

        assert_eq!(
            lines[0],
            "likely next steps (type a number, or your own task):"
        );
        assert!(lines[1].starts_with("  1) continue with a 10.00M cache-miss budget"), "{lines:?}");
        for line in &lines[1..] {
            for command in ["/resume", "/result", "/stats", "/new"] {
                assert!(!line.contains(command), "{command} leaked into {line:?}");
            }
        }
        assert_eq!(lines.len(), 4, "header + at most three offers: {lines:?}");
        assert!(format_next_actions(&[]).is_empty());
    }

    #[test]
    fn never_more_than_three_offers() {
        let mut outcome = outcome("failed");
        outcome.error_code = Some("TOKEN_BUDGET".to_string());
        outcome.resumable = true;
        outcome.coding = true;
        outcome.digest.problems = vec!["p".to_string()];
        outcome.digest.files = vec!["browser4-rest/src/main/kotlin/A.kt".to_string()];
        outcome.digest.next_suggestions = vec!["s1".to_string(), "s2".to_string()];

        assert_eq!(next_actions(&outcome).len(), NEXT_ACTIONS);
    }

    #[test]
    fn module_of_reads_the_segment_before_src() {
        assert_eq!(
            module_of("browser4-rest/src/main/kotlin/A.kt").as_deref(),
            Some("browser4-rest")
        );
        assert_eq!(
            module_of("cli/browser4-cli/src/main.rs").as_deref(),
            Some("browser4-cli")
        );
        assert_eq!(module_of("docs/agent.md").as_deref(), Some("docs"));
        // A bare file name has no module, and a Windows drive letter is not one.
        assert_eq!(module_of("build.gradle.kts"), None);
        assert_eq!(module_of("C:/x/src/y.kt").as_deref(), Some("x"));
    }

    #[test]
    fn action_selection_accepts_only_numbers_in_range() {
        assert_eq!(action_selection(" 2 ", 3), Some(1));
        assert_eq!(action_selection("3", 3), Some(2));
        assert_eq!(action_selection("0", 3), None);
        assert_eq!(action_selection("4", 3), None);
        assert_eq!(action_selection("two", 3), None);
        assert_eq!(action_selection("1", 0), None);
    }

    #[test]
    fn parse_resume_args_reads_a_budget_and_an_id() {
        assert_eq!(parse_resume_args("").unwrap(), (None, None));
        assert_eq!(
            parse_resume_args("--budget 10000000").unwrap(),
            (None, Some(10_000_000))
        );
        assert_eq!(
            parse_resume_args("abc --budget 0").unwrap(),
            (Some("abc".to_string()), Some(0))
        );
        assert_eq!(
            parse_resume_args("--budget unlimited").unwrap(),
            (None, Some(0))
        );
        assert!(parse_resume_args("--budget lots").is_err());
        assert!(parse_resume_args("--budget -5").is_err());
        assert!(parse_resume_args("--budget").is_err());
        assert!(parse_resume_args("--wat").is_err());
    }

    #[test]
    fn continued_budget_doubles_only_a_real_cap() {
        assert_eq!(continued_budget(Some(5_000_000)), Some(10_000_000));
        assert_eq!(continued_budget(Some(0)), None, "unlimited has nothing to double");
        assert_eq!(continued_budget(None), None);
        assert_eq!(continued_budget(Some(u64::MAX)), Some(u64::MAX), "saturating");
    }

    #[test]
    fn the_status_line_has_no_trailing_space_and_tails_the_message() {
        let running = StatusProgress {
            word: "running".to_string(),
            tools: 12,
            message: Some("collecting product details".to_string()),
            ..Default::default()
        };
        assert_eq!(
            status_line("5b0c3f2a", &running, None, None),
            "task 5b0c3f2a · running · 12 step(s) — collecting product details"
        );

        // No steps, no message: no dangling separator, no trailing space.
        let idle = StatusProgress {
            word: "running".to_string(),
            ..Default::default()
        };
        assert_eq!(
            status_line("5b0c3f2a", &idle, None, None),
            "task 5b0c3f2a · running"
        );
        assert!(!status_line("5b0c3f2a", &idle, None, None).ends_with(' '));

        // A blank message is the same as no message.
        let blank = StatusProgress {
            word: "done".to_string(),
            tools: 3,
            message: Some("  ".to_string()),
            ..Default::default()
        };
        assert_eq!(
            status_line("5b0c3f2a", &blank, None, None),
            "task 5b0c3f2a · done · 3 step(s)"
        );

        // A live run adds how long it has been going and the step in flight: the
        // two things "is it moving?" actually needs, which a status word cannot say.
        assert_eq!(
            status_line(
                "5b0c3f2a",
                &running,
                Some(Duration::from_secs(83)),
                Some(("#7 b4.run(args=\"goto …\")", Duration::from_secs(12))),
            ),
            "task 5b0c3f2a · running · 12 step(s) · 1m23s — #7 b4.run(args=\"goto …\") (12s ago)"
        );
        // The last step wins over the backend's generic message.
        assert!(
            !status_line(
                "5b0c3f2a",
                &running,
                Some(Duration::from_secs(83)),
                Some(("b4.run", Duration::from_secs(2))),
            )
            .contains("collecting product details")
        );
    }

    // ---- session chrome (P1-6 / P1-7 / P1-8 / P1-10) and the JSON array ------

    #[test]
    fn the_banner_lists_only_non_default_knobs() {
        let client = Client::builder().build().expect("client");

        let default_repl = Repl::new(&client, "http://localhost:1", &json!({}), None);
        let lines = default_repl.banner_lines();
        assert_eq!(lines.len(), 3, "{lines:?}");
        // An unnamed session names its own id: it is not the backend's DEFAULT pool
        // any more, so the banner must say what the session is bound to.
        assert!(
            lines[0].contains(&format!("session={}", interactive_session_base())),
            "{lines:?}"
        );
        // `engine=` is gone from the banner entirely: the CLI tool loop is the only
        // engine left, so there is nothing for the reader to choose or compare.
        for knob in ["engine=", "coding=", "access=", "budget=", "quiet"] {
            assert!(!lines[0].contains(knob), "default shows no {knob}: {lines:?}");
        }
        assert!(
            lines[1].contains("type a task") && lines[1].contains("Ctrl+C cancels"),
            "{lines:?}"
        );
        // The web console shares this session: the URL carries the id, so opening it
        // continues the same context instead of starting a parallel one.
        let session = default_repl.session_id().expect("a session id");
        assert!(
            lines[2].contains("/agent.html?session=")
                && lines[2].contains(&*urlencoding::encode(&session)),
            "{lines:?}"
        );

        let tuned = Repl::new(
            &client,
            "http://localhost:1",
            &json!({"coding": true, "access": "read-build", "tokenBudget": 5_000_000}),
            None,
        );
        let first = &tuned.banner_lines()[0];
        assert!(first.contains("coding=on"), "{first}");
        assert!(first.contains("access=read-build"), "{first}");
        assert!(first.contains("budget=5.00M"), "{first}");
    }

    /// `--add-dir` is a session-wide grant in `-i` mode: every task of the session
    /// carries it, and the banner names the folders so a long session's grants are
    /// visible without re-reading the command line.
    #[test]
    fn the_repl_forwards_added_dirs_and_names_them_in_the_banner() {
        let client = Client::builder().build().expect("client");
        let repl = Repl::new(
            &client,
            "http://localhost:1",
            &json!({"addDirs": ["/corpus/a", "/corpus/b"]}),
            None,
        );

        assert_eq!(
            repl.payload()["addDirs"],
            json!(["/corpus/a", "/corpus/b"]),
            "every task of the session keeps the grant"
        );
        let first = &repl.banner_lines()[0];
        assert!(first.contains("add-dir=/corpus/a,/corpus/b"), "{first}");

        // No flag: the payload must not carry the key at all (workspace-only boundary).
        let plain = Repl::new(&client, "http://localhost:1", &json!({}), None);
        assert!(plain.payload().get("addDirs").is_none(), "{:?}", plain.payload());
        assert!(!plain.banner_lines()[0].contains("add-dir="), "{:?}", plain.banner_lines());
    }

    /// `--workspace <dir>` is session-wide in `-i` mode, exactly like `--add-dir`:
    /// every task of the session runs in that directory, in place, so the banner has
    /// to name it — a long session must not have to remember the path from the command
    /// line it started with.
    #[test]
    fn the_repl_forwards_the_workspace_and_names_it_in_the_banner() {
        let client = Client::builder().build().expect("client");
        let repl = Repl::new(
            &client,
            "http://localhost:1",
            &json!({"workspace": " /corpus/in-place "}),
            None,
        );

        assert_eq!(repl.payload()["workspace"], json!("/corpus/in-place"));
        let first = &repl.banner_lines()[0];
        assert!(first.contains("workspace=/corpus/in-place"), "{first}");

        // No flag: the payload must not carry the key at all (per-task workspace).
        let plain = Repl::new(&client, "http://localhost:1", &json!({}), None);
        assert!(plain.payload().get("workspace").is_none(), "{:?}", plain.payload());
        assert!(!plain.banner_lines()[0].contains("workspace="), "{:?}", plain.banner_lines());
    }

    /// `--unrestricted` is a session-wide power grant in `-i` mode, exactly like
    /// `--add-dir`: every task the session submits carries it, the banner names it
    /// (a grant that removes every rail must never be silent), and a session that
    /// did not ask for it never sends the key at all.
    #[test]
    fn the_repl_forwards_unrestricted_and_names_it_in_the_banner() {
        let client = Client::builder().build().expect("client");
        let repl = Repl::new(
            &client,
            "http://localhost:1",
            &json!({"unrestricted": true}),
            None,
        );

        assert!(repl.unrestricted);
        assert_eq!(
            repl.payload()["unrestricted"],
            json!(true),
            "every task of the session keeps the grant: {:?}",
            repl.payload()
        );
        let first = &repl.banner_lines()[0];
        assert!(first.contains("unrestricted"), "{first}");

        let plain = Repl::new(&client, "http://localhost:1", &json!({}), None);
        assert!(!plain.unrestricted);
        assert!(
            plain.payload().get("unrestricted").is_none(),
            "an absent flag must not look like a decision: {:?}",
            plain.payload()
        );
        assert!(
            !plain.banner_lines()[0].contains("unrestricted"),
            "{:?}",
            plain.banner_lines()
        );
    }

    /// `/add-dir` is the live counterpart of `--add-dir`: a long session discovers
    /// mid-way that the work lives in another folder, and restarting it to add one
    /// directory would throw away the context the user is steering.
    #[test]
    fn the_session_grants_a_folder_mid_way_with_add_dir() {
        let client = Client::builder().build().expect("client");
        let mut repl = Repl::new(&client, "http://localhost:1", &json!({}), None);
        // The commands print their confirmation; the assertions are about state.
        repl.quiet = true;

        let first = std::env::temp_dir().join(format!("b4-repl-add-dir-{}", std::process::id()));
        let second = std::env::temp_dir().join(format!("b4-repl-add-dir-2-{}", std::process::id()));
        repl.add_dir(first.to_string_lossy().as_ref());
        repl.add_dir(second.to_string_lossy().as_ref());
        // The same folder twice is one grant, not a duplicate entry.
        repl.add_dir(first.to_string_lossy().as_ref());

        let granted = repl
            .payload()
            .get("addDirs")
            .and_then(|value| value.as_array())
            .cloned()
            .expect("the grant must reach the task payload");
        assert_eq!(granted.len(), 2, "{granted:?}");
        assert_eq!(granted[0], json!(first.to_string_lossy()), "{granted:?}");
        assert_eq!(granted[1], json!(second.to_string_lossy()), "{granted:?}");

        // `/dirs clear` drops the session's grants.
        repl.print_dirs("clear");
        assert!(repl.add_dirs.is_empty());
        assert!(
            repl.payload().get("addDirs").is_none(),
            "a cleared session must submit no grant: {:?}",
            repl.payload()
        );
    }

    /// A relative `/add-dir` is resolved against this shell's directory, the same
    /// way the launch flag resolves it — the backend's CWD is the runtime bundle.
    #[test]
    fn the_session_resolves_a_relative_add_dir() {
        let client = Client::builder().build().expect("client");
        let mut repl = Repl::new(&client, "http://localhost:1", &json!({}), None);
        repl.quiet = true;

        repl.add_dir("corpus-relative");

        let granted = repl.add_dirs.first().cloned().expect("one grant");
        assert!(
            std::path::Path::new(&granted).is_absolute(),
            "a relative folder must be resolved before it is sent: {granted}"
        );
        assert!(granted.ends_with("corpus-relative"), "{granted}");
    }

    /// The dispatch table must route `/add-dir` and `/dirs`: a slash command that
    /// silently fell through to "unknown command" would make a live grant look
    /// supported while doing nothing.
    #[tokio::test]
    async fn slash_commands_route_add_dir_and_dirs() {
        let client = Client::builder().build().expect("client");
        let mut repl = Repl::new(&client, "http://localhost:1", &json!({}), None);
        repl.quiet = true;

        let dir = std::env::temp_dir().join(format!("b4-slash-add-dir-{}", std::process::id()));
        let dir_arg = dir.to_string_lossy().to_string();
        // The command arrives without the leading slash (see `handle_line`).
        assert!(
            repl.handle_slash_command(&format!("add-dir {dir_arg}"))
                .await
                .expect("slash commands cannot fail the session")
        );
        assert_eq!(repl.add_dirs, vec![dir_arg]);

        // A typo is an unknown command and must not add a folder.
        assert!(repl.handle_slash_command("add-dirr /tmp/nope").await.unwrap());
        assert_eq!(repl.add_dirs.len(), 1, "{:?}", repl.add_dirs);

        assert!(repl.handle_slash_command("dirs clear").await.unwrap());
        assert!(repl.add_dirs.is_empty());
    }

    #[test]
    fn the_submit_label_is_one_line_and_bounded() {
        assert_eq!(
            task_label("Summarize the  pricing\npage"),
            "Summarize the pricing page"
        );
        let long = "x".repeat(120);
        assert_eq!(task_label(&long).chars().count(), 61, "60 chars + ellipsis");
        assert!(task_label(&long).ends_with('…'));
    }

    #[test]
    fn color_enabled_for_follows_the_four_inputs() {
        assert!(color_enabled_for(true, false, false, false));
        assert!(
            !color_enabled_for(false, false, false, false),
            "a pipe is not a terminal"
        );
        assert!(!color_enabled_for(true, true, false, false), "--quiet");
        assert!(!color_enabled_for(true, false, true, false), "--json");
        assert!(!color_enabled_for(true, false, false, true), "NO_COLOR");
    }

    /// P0-5: the scalars keep describing the last task, but the array keeps every
    /// task of the session — a harness that runs two tasks can see both.
    #[test]
    fn every_released_task_lands_in_the_tasks_array() {
        let client = Client::builder().build().expect("client");
        let mut repl = Repl::new(&client, "http://localhost:1", &json!({}), None);

        repl.release_current(
            TaskFollower::new("t1", false, false, true),
            "done",
            true,
        );
        repl.release_current(
            TaskFollower::new("t2", false, false, true),
            "cancelled",
            true,
        );

        assert_eq!(repl.tasks_json.len(), 2, "{:?}", repl.tasks_json);
        assert_eq!(repl.tasks_json[0]["taskId"], json!("t1"));
        assert_eq!(repl.tasks_json[0]["status"], json!("done"));
        assert_eq!(repl.tasks_json[0]["isDone"], json!(true));
        assert!(repl.tasks_json[0]["elapsedMs"].is_u64());
        assert_eq!(repl.tasks_json[1]["taskId"], json!("t2"));
        assert_eq!(repl.tasks_json[1]["status"], json!("cancelled"));
        // The documented compatibility promise: scalars name the last task.
        assert_eq!(repl.last_task.as_deref(), Some("t2"));
    }

    #[test]
    fn parse_toggle_accepts_on_off_and_a_bare_flip() {
        assert_eq!(parse_toggle(""), Some(None));
        assert_eq!(parse_toggle("  "), Some(None));
        assert_eq!(parse_toggle("on"), Some(Some(true)));
        assert_eq!(parse_toggle("ON"), Some(Some(true)));
        assert_eq!(parse_toggle("true"), Some(Some(true)));
        assert_eq!(parse_toggle("1"), Some(Some(true)));
        assert_eq!(parse_toggle("off"), Some(Some(false)));
        assert_eq!(parse_toggle("0"), Some(Some(false)));
        assert_eq!(parse_toggle("nonsense"), None);
    }

    /// `/verbose`: round markers and fast successes are silent by default and
    /// appear on demand (P2-2).
    #[test]
    fn verbose_shows_round_markers_and_fast_successes() {
        let mut renderer = Renderer::new(Instant::now(), false, false);

        assert!(
            renderer.format(&event("round.start")).is_none(),
            "rounds are quiet by default"
        );
        let mut fast = event("tool.result");
        fast.tool = Some("b4.run".to_string());
        fast.ok = Some(true);
        fast.duration_ms = Some(40);
        assert!(
            renderer.format(&fast).is_none(),
            "a fast success prints nothing by default"
        );

        renderer.verbose = true;
        let mut round = event("round.start");
        round.turn = Some(2);
        let line = renderer.format(&round).expect("verbose shows round markers");
        assert!(line.contains("round 2"), "{line}");
        let line = renderer.format(&fast).expect("verbose shows fast successes");
        assert!(line.contains("ok in 40ms"), "{line}");
    }

    /// `model.intent`: the purpose the model states for the next step is its own kind of
    /// row — shown by default, hidden by `/intent off`, independent of the tool rows.
    #[test]
    fn intent_line_renders_and_the_switch_hides_it() {
        let mut renderer = Renderer::new(Instant::now(), false, false);
        let mut intent = event("model.intent");
        intent.text = Some("Intent: open the product page — to read its price".to_string());
        let line = renderer
            .format(&intent)
            .expect("the intent line prints by default");
        assert!(line.contains("open the product page"), "{line}");
        assert!(line.contains('»'), "the intent row has its own marker: {line}");

        renderer.show_intent = false;
        assert!(renderer.format(&intent).is_none(), "/intent off hides it");

        // The tool rows have their own switch: hiding the intent does not silence them.
        let mut call = event("tool.call");
        call.tool = Some("b4.run".to_string());
        assert!(renderer.format(&call).is_some());
    }

    /// `/tools off` hides the tool rows but must keep the call bookkeeping intact, or a
    /// result that arrives while they are hidden would shift the `#n` of a later call.
    #[test]
    fn tool_rows_can_be_hidden_without_disturbing_the_numbering() {
        let mut renderer = Renderer::new(Instant::now(), false, false);
        renderer.show_tool_calls = false;
        let mut first = event("tool.call");
        first.tool = Some("b4.run".to_string());
        assert!(renderer.format(&first).is_none(), "/tools off hides the call");

        let mut result = event("tool.result");
        result.tool = Some("b4.run".to_string());
        result.ok = Some(false);
        assert!(
            renderer.format(&result).is_none(),
            "/tools off hides the result too"
        );
        assert!(
            renderer.pending_calls.is_empty(),
            "the hidden result still drains its call"
        );

        renderer.show_tool_calls = true;
        let mut second = event("tool.call");
        second.tool = Some("fill".to_string());
        let line = renderer.format(&second).expect("shown again");
        assert!(
            line.contains("#2"),
            "the hidden call still consumed #1: {line}"
        );
    }

    /// `/intent off` reaches the backend, not only the renderer: the line is produced
    /// because the prompt asks for it, so hiding it must stop the request. "On" sends
    /// nothing, keeping the server default as the single definition of the switch.
    #[test]
    fn payload_carries_intent_only_while_it_is_switched_off() {
        let client = Client::builder().build().expect("client");
        let mut repl = Repl::new(&client, "http://localhost:1", &json!({}), None);
        assert_eq!(repl.payload().get("intent"), None, "the default sends nothing");
        repl.set_intent("off");
        assert_eq!(repl.payload().get("intent"), Some(&json!(false)));
        repl.set_intent("on");
        assert_eq!(repl.payload().get("intent"), None);
    }

    /// `/quiet` and `/verbose` must reach the follower that is already running —
    /// a toggle that only applies to the next task is a bug waiting to be filed.
    #[test]
    fn the_session_toggles_reach_the_live_follower() {
        let client = Client::builder().build().expect("client");
        let mut repl = Repl::new(&client, "http://localhost:1", &json!({}), None);
        repl.current = Some(TaskFollower::new("t1", false, true, false));
        assert!(
            repl.current.as_ref().expect("follower").heartbeats_enabled(),
            "a watched session starts with heartbeats"
        );

        repl.set_verbose("on");
        assert!(repl.verbose);
        assert!(
            repl.current.as_ref().expect("follower").renderer.verbose,
            "verbose must reach the running follower"
        );

        repl.set_intent("off");
        assert!(!repl.show_intent);
        assert!(
            !repl.current.as_ref().expect("follower").renderer.show_intent,
            "intent must reach the running follower"
        );
        repl.set_tool_calls("off");
        assert!(
            !repl.current
                .as_ref()
                .expect("follower")
                .renderer
                .show_tool_calls,
            "the tool switch must reach the running follower"
        );

        repl.set_quiet("on");
        assert!(repl.quiet);
        assert!(
            repl.current.as_ref().expect("follower").renderer.quiet,
            "quiet must reach the running follower"
        );
        assert!(
            !repl.current.as_ref().expect("follower").heartbeats_enabled(),
            "a silenced session must not keep printing heartbeats"
        );

        // A bare command flips, garbage changes nothing.
        repl.set_verbose("");
        assert!(!repl.verbose);
        repl.set_verbose("nonsense");
        assert!(!repl.verbose);
        repl.set_quiet("off");
        assert!(!repl.quiet);
    }

    #[test]
    fn parse_task_stats_reads_counters_and_the_tool_breakdown() {
        let body = r#"{
            "taskId": "t1",
            "status": "done",
            "processState": "completed",
            "isDone": true,
            "elapsedMs": 41300,
            "stats": {
                "rounds": 3, "modelRequests": 11, "toolCalls": 39, "toolFailures": 2,
                "steerMessages": 1, "inputTokens": 48231, "outputTokens": 6120,
                "totalTokens": 54351, "events": 132, "droppedEvents": 4,
                "toolCounts": {"b4.run": 12, "browser_snapshot": 8}
            }
        }"#;

        let report = parse_task_stats(body).expect("stats must parse");
        assert_eq!(report.task_id, "t1");
        assert_eq!(report.status, "done");
        assert!(report.is_done);
        assert_eq!(report.elapsed_ms, Some(41_300));
        assert!(!report.local, "a served report is not a local tally");

        let stats = &report.stats;
        assert_eq!(stats.rounds, 3);
        assert_eq!(stats.model_requests, 11);
        assert_eq!(stats.tool_calls, 39);
        assert_eq!(stats.tool_failures, 2);
        assert_eq!(stats.steer_messages, 1);
        assert_eq!(stats.input_tokens, 48_231);
        assert_eq!(stats.output_tokens, 6_120);
        assert_eq!(stats.total_tokens, 54_351);
        assert_eq!(stats.cached_input_tokens, 0, "an older backend reports no cache counters");
        assert!(!stats.cache_reported);
        assert_eq!(stats.events, 132);
        assert_eq!(stats.dropped_events, 4);
        assert!(stats.tokens_reported());
        assert_eq!(
            stats.top_tools(2),
            vec![("b4.run".to_string(), 12), ("browser_snapshot".to_string(), 8)]
        );
    }

    #[test]
    fn parse_task_stats_tolerates_missing_fields_but_not_a_counter_less_body() {
        let report = parse_task_stats(r#"{"taskId":"t2","stats":{}}"#)
            .expect("an empty counter set is still a report");
        assert_eq!(report.status, "unknown");
        assert_eq!(report.stats.rounds, 0);
        assert!(!report.stats.tokens_reported());

        assert!(
            parse_task_stats(r#"{"taskId":"t2"}"#).is_err(),
            "a body with no counters has nothing to report"
        );
        assert!(parse_task_stats("<html>oops</html>").is_err());
    }

    #[test]
    fn run_stats_observe_mirrors_the_backend_aggregation() {
        let mut stats = RunStats::default();
        stats.observe(&stats_event("task.started", None, None));
        stats.observe(&stats_event("round.start", None, None));
        stats.observe(&stats_event("tool.call", Some("b4.run"), None));
        stats.observe(&stats_event("tool.call", Some("b4.run"), None));
        stats.observe(&stats_event("tool.result", Some("b4.run"), Some(false)));
        stats.observe(&stats_event("tool.result", Some("b4.run"), Some(true)));
        stats.observe(&stats_event("steer", None, None));
        let mut usage = stats_event("run.usage", None, None);
        usage.input_tokens = Some(100);
        usage.output_tokens = Some(20);
        stats.observe(&usage);

        assert_eq!(stats.events, 8);
        assert_eq!(stats.rounds, 1);
        assert_eq!(stats.tool_calls, 2);
        assert_eq!(stats.tool_failures, 1);
        assert_eq!(stats.steer_messages, 1);
        assert_eq!(stats.model_requests, 1);
        assert_eq!(stats.input_tokens, 100);
        assert_eq!(stats.output_tokens, 20);
        assert_eq!(
            stats.total_tokens, 120,
            "a usage step without a provider total is input + output"
        );
        assert_eq!(stats.top_tools(3), vec![("b4.run".to_string(), 2)]);
    }

    #[test]
    fn run_stats_observe_accumulates_the_prompt_cache_breakdown() {
        let mut stats = RunStats::default();
        let mut first = stats_event("run.usage", None, None);
        first.input_tokens = Some(1_000);
        first.cached_input_tokens = Some(800);
        stats.observe(&first);
        let mut second = stats_event("run.usage", None, None);
        second.input_tokens = Some(500);
        second.cached_input_tokens = Some(450);
        second.cache_write_input_tokens = Some(20);
        stats.observe(&second);
        // A request whose provider disclosed nothing must not reset the counters.
        let mut third = stats_event("run.usage", None, None);
        third.input_tokens = Some(100);
        stats.observe(&third);

        assert_eq!(stats.input_tokens, 1_600);
        assert_eq!(stats.cached_input_tokens, 1_250);
        assert_eq!(stats.cache_write_input_tokens, 20);
        assert!(stats.cache_reported);
        assert!((stats.cache_hit_ratio().unwrap() - 1_250.0 / 1_600.0).abs() < 1e-9);
    }

    #[test]
    fn an_unreported_prompt_cache_is_unknown_not_zero_percent() {
        let mut stats = RunStats::default();
        let mut usage = stats_event("run.usage", None, None);
        usage.input_tokens = Some(700);
        stats.observe(&usage);

        assert!(!stats.cache_reported);
        assert_eq!(stats.cache_hit_ratio(), None);
    }

    #[test]
    fn format_stats_report_lists_llm_tokens_and_tools() {
        let lines = format_stats_report(&a_served_stats_report()).join("\n");

        assert!(lines.contains("t1 · done · 41.3s"), "{lines}");
        assert!(lines.contains("3 round(s) · 11 request(s)"), "{lines}");
        assert!(
            lines.contains("in 48,231 · out 6,120 · total 54,351"),
            "{lines}"
        );
        assert!(
            lines.contains("39 call(s) · 2 failed (b4.run 12, browser_snapshot 8)"),
            "{lines}"
        );
        assert!(lines.contains("132"), "{lines}");
        assert!(lines.contains("1 steering message(s)"), "{lines}");
        assert!(
            lines.contains("cache   38,585 read · 120 written (80.0% hit)"),
            "the cache line reports reads, writes and the run's hit ratio:\n{lines}"
        );
        assert!(
            !lines.contains('⚠'),
            "a served report must never be labelled local:\n{lines}"
        );
    }

    #[test]
    fn format_stats_report_pairs_tool_calls_with_file_mutations() {
        // "39 tool calls / 4 files changed" is the convergence signal the report used to
        // lack entirely (issue #652): the pair now comes from the backend's gauges.
        let mut report = a_served_stats_report();
        report.mutations = Some(4);
        report.read_only_rounds = Some(2);
        let lines = format_stats_report(&report).join("\n");
        assert!(
            lines.contains("files   4 changed · 2 round(s) without a change"),
            "{lines}"
        );

        // A run that has changed nothing while running tools is called out.
        report.mutations = Some(0);
        report.read_only_rounds = Some(6);
        let stalled = format_stats_report(&report).join("\n");
        assert!(stalled.contains("files   0 changed"), "{stalled}");
        assert!(stalled.contains("not converging"), "{stalled}");

        // A backend that never reported a gauge prints no line at all: unknown is not
        // "0 files changed" (a browsing task does not track mutations).
        report.mutations = None;
        report.read_only_rounds = None;
        let silent = format_stats_report(&report).join("\n");
        assert!(!silent.contains("files"), "{silent}");
    }

    #[test]
    fn parse_task_stats_reads_the_prompt_cache_breakdown() {
        let body = r#"{
            "taskId": "t3",
            "status": "done",
            "isDone": true,
            "stats": {
                "modelRequests": 2, "inputTokens": 2000, "outputTokens": 100,
                "totalTokens": 2100, "cachedInputTokens": 1500,
                "cacheWriteInputTokens": 88, "cacheReported": true
            }
        }"#;

        let stats = parse_task_stats(body).expect("stats must parse").stats;

        assert_eq!(stats.cached_input_tokens, 1_500);
        assert_eq!(stats.cache_write_input_tokens, 88);
        assert!(stats.cache_reported);
        assert_eq!(stats.cache_hit_ratio(), Some(0.75));
    }

    #[test]
    fn parse_task_stats_infers_cache_report_from_positive_counters() {
        // A backend that predates `cacheReported` still reports the counters; a
        // positive one proves the provider disclosed the cache.
        let inferred = parse_task_stats(
            r#"{"taskId":"t4","stats":{"inputTokens":1000,"cachedInputTokens":700,
                "cacheWriteInputTokens":0,"totalTokens":1000}}"#,
        )
        .expect("stats must parse")
        .stats;
        assert!(inferred.cache_reported);
        assert_eq!(inferred.cache_hit_ratio(), Some(0.7));

        let unknown = parse_task_stats(
            r#"{"taskId":"t5","stats":{"inputTokens":700,"totalTokens":700}}"#,
        )
        .expect("stats must parse")
        .stats;
        assert!(!unknown.cache_reported, "no counters and no flag is 'unknown'");
        assert_eq!(unknown.cache_hit_ratio(), None);
    }

    #[test]
    fn format_stats_report_omits_the_cache_line_when_unreported() {
        let mut report = a_served_stats_report();
        report.stats.cached_input_tokens = 0;
        report.stats.cache_write_input_tokens = 0;
        report.stats.cache_reported = false;

        let lines = format_stats_report(&report).join("\n");

        assert!(lines.contains("in 48,231"), "{lines}");
        assert!(!lines.contains("cache   "), "unknown cache must not print as 0%:\n{lines}");
    }

    #[test]
    fn usage_line_shows_the_run_cache_hit_ratio() {
        let mut renderer = Renderer::new(Instant::now(), false, false);
        let mut usage = event("run.usage");
        usage.input_tokens = Some(1_000);
        usage.cached_input_tokens = Some(750);
        usage.cumulative_tokens = Some(1_000);
        usage.budget_tokens = Some(0);

        let line = renderer.format_usage(&usage).expect("the first usage line is due");

        // The number is the charged (cache-miss) amount, so it is labelled as the
        // budget rather than as total tokens.
        assert!(line.contains("budget 1,000"), "{line}");
        assert!(line.contains("cache 750 (75%)"), "{line}");
    }

    #[test]
    fn the_exhausted_line_names_the_cache_miss_budget() {
        let mut renderer = Renderer::new(Instant::now(), false, false);
        let mut usage = event("run.usage");
        usage.input_tokens = Some(5_000_000);
        usage.cumulative_tokens = Some(5_000_100);
        usage.budget_tokens = Some(5_000_000);

        let line = renderer.format_usage(&usage).expect("the exhaustion line is due");

        assert!(line.contains("cache-miss token budget exhausted"), "{line}");
    }

    #[test]
    fn usage_line_omits_the_cache_part_when_unreported() {
        let mut renderer = Renderer::new(Instant::now(), false, false);
        let mut usage = event("run.usage");
        usage.input_tokens = Some(1_000);
        usage.cumulative_tokens = Some(1_000);
        usage.budget_tokens = Some(0);

        let line = renderer.format_usage(&usage).expect("the first usage line is due");

        assert!(!line.contains("cache"), "unknown cache must stay silent: {line}");
    }

    #[test]
    fn format_stats_report_is_honest_about_unknown_tokens_and_local_counts() {
        let report = TaskStatsReport {
            task_id: "t1".to_string(),
            status: "running".to_string(),
            is_done: false,
            elapsed_ms: None,
            stats: RunStats {
                model_requests: 2,
                ..Default::default()
            },
            local: true,
            mutations: None,
            read_only_rounds: None,
        };
        let lines = format_stats_report(&report).join("\n");
        assert!(
            lines.contains("not reported by the provider"),
            "2 requests with no token counters is 'unknown', not '0':\n{lines}"
        );
        assert!(lines.contains("counted by this session"), "{lines}");
        assert!(lines.contains("t1 · running"), "no duration must not print one:\n{lines}");

        // A queued (or never-inferred) task has made no request at all.
        let mut queued = report.clone();
        queued.stats.model_requests = 0;
        let lines = format_stats_report(&queued).join("\n");
        assert!(lines.contains("no model request yet"), "{lines}");
    }

    #[test]
    fn format_run_duration_scales_to_minutes_and_hours() {
        assert_eq!(format_run_duration(850), "0.8s");
        assert_eq!(format_run_duration(18_400), "18.4s");
        assert_eq!(format_run_duration(192_000), "3m12s");
        assert_eq!(format_run_duration(3_840_000), "1h04m");
    }

    #[test]
    fn format_thousands_groups_digits() {
        assert_eq!(format_thousands(0), "0");
        assert_eq!(format_thousands(999), "999");
        assert_eq!(format_thousands(1_000), "1,000");
        assert_eq!(format_thousands(54_351), "54,351");
        assert_eq!(format_thousands(1_234_567), "1,234,567");
    }

    #[test]
    fn task_event_to_json_carries_token_usage() {
        let mut usage = event("run.usage");
        usage.input_tokens = Some(120);
        usage.total_tokens = Some(150);

        let json = usage.to_json("t1");
        assert_eq!(json["inputTokens"], 120);
        assert_eq!(json["totalTokens"], 150);
        assert!(json.get("outputTokens").is_none());
    }

    #[test]
    fn task_event_to_json_carries_the_prompt_cache_breakdown() {
        let mut usage = event("run.usage");
        usage.input_tokens = Some(1_000);
        usage.cached_input_tokens = Some(900);
        usage.cache_write_input_tokens = Some(88);

        let json = usage.to_json("t1");

        assert_eq!(json["cachedInputTokens"], 900);
        assert_eq!(json["cacheWriteInputTokens"], 88);
        // `null` (provider disclosed nothing) stays absent rather than 0.
        let mut plain = event("run.usage");
        plain.input_tokens = Some(10);
        let json = plain.to_json("t1");
        assert!(json.get("cachedInputTokens").is_none());
    }

    // ---- follower resilience and output modes ------------------------------

    #[test]
    fn output_gates_keep_machine_streams_clean() {
        // NDJSON: a prose notice would make the stream unparseable.
        assert!(!notice_enabled(true, false), "ndjson must stay JSON-only");
        assert!(notice_enabled(false, false));
        assert!(!notice_enabled(false, true), "--quiet suppresses notices");
        assert!(!notice_enabled(true, true));

        // Human output: on by default, off under --quiet. (The `--json` half is
        // exercised by the e2e scenarios — it is process-wide state a unit test
        // must not toggle for its neighbours.)
        assert!(human_output_enabled(false));
        assert!(!human_output_enabled(true));
    }

    #[test]
    fn parse_status_progress_flags_an_unknown_task() {
        let not_found = parse_status_progress(
            r#"{"taskId":"x","status":"failed","statusCode":404,"isDone":true,
                "message":"No task found with id 'x'."}"#,
        );
        assert!(not_found.not_found, "a 404 envelope is not a task failure");
        assert!(not_found.done);

        let running = parse_status_progress(r#"{"status":"running","statusCode":102}"#);
        assert!(!running.not_found);
        assert!(!running.done);

        // The message alone is enough (older envelopes carry no statusCode).
        let message_only = parse_status_progress(
            r#"{"status":"failed","isDone":true,"message":"No agent task found with id 'y'"}"#,
        );
        assert!(message_only.not_found);
    }

    /// One scripted HTTP answer: request path, status, body.
    type StubRoute = (&'static str, u16, &'static str);

    /// An HTTP stub for the follower and the interactive session.
    ///
    /// Answers are keyed by request **path** (a path may hold several answers,
    /// served in order) rather than by arrival order: a positional script hands
    /// the next answer to *whatever* connects next, so an unexpected connection
    /// silently desynchronizes the test and it fails for a reason that has nothing
    /// to do with the code under test. Unknown paths answer 404 without consuming
    /// a queued answer.
    struct HttpStub {
        base_url: String,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl HttpStub {
        fn start(routes: Vec<StubRoute>) -> Self {
            use std::collections::{HashMap, VecDeque};
            use std::io::Write;
            use std::sync::atomic::{AtomicBool, Ordering};
            use std::sync::Arc;

            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("stub bind");
            let port = listener.local_addr().expect("stub addr").port();
            listener.set_nonblocking(true).expect("stub nonblocking");
            let stop = Arc::new(AtomicBool::new(false));
            let stop_flag = Arc::clone(&stop);
            let handle = std::thread::spawn(move || {
                let mut queues: HashMap<String, VecDeque<(u16, &'static str)>> = HashMap::new();
                for (path, status, body) in routes {
                    queues
                        .entry(path.to_string())
                        .or_default()
                        .push_back((status, body));
                }
                while !stop_flag.load(Ordering::Relaxed) {
                    let stream = listener.accept();
                    let Ok((mut stream, _)) = stream else {
                        if stop_flag.load(Ordering::Relaxed) {
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        continue;
                    };
                    // Windows hands the accepted socket the listener's
                    // non-blocking mode: without this, the first read returns
                    // WouldBlock before the request arrives, the stub answers (and
                    // closes) early, and the client fails with "error sending
                    // request" — which showed up as an unrelated test failing.
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                    let request = read_http_request(&mut stream);
                    let path = request
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or("/")
                        .split('?')
                        .next()
                        .unwrap_or("/")
                        .to_string();
                    let (status, body) = queues
                        .get_mut(&path)
                        .and_then(|queue| queue.pop_front())
                        .unwrap_or((404, "not scripted"));
                    let response = format!(
                        "HTTP/1.1 {status} {}\r\nContent-Type: text/html; charset=utf-8\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        if status == 200 { "OK" } else { "Not Found" },
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                }
            });
            Self {
                base_url: format!("http://127.0.0.1:{port}"),
                stop,
                handle: Some(handle),
            }
        }

        fn join(mut self) {
            use std::sync::atomic::Ordering;
            self.stop.store(true, Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    /// Read one HTTP request (headers plus a `Content-Length` body).
    ///
    /// The body must be consumed before the answer: responding and closing while
    /// the client is still writing makes it fail with "connection closed before
    /// message completed".
    fn read_http_request(stream: &mut std::net::TcpStream) -> String {
        use std::io::Read;

        let mut data = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => {
                    data.extend_from_slice(&chunk[..read]);
                    if let Some(end) = data.windows(4).position(|window| window == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&data[..end]).to_lowercase();
                        let length = head
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length:"))
                            .and_then(|value| value.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        if data.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => continue,
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&data).to_string()
    }

    #[test]
    fn parse_next_seq_reads_the_cursor_from_a_body_json_rejects() {
        // `nextSeq` is serialized before `events`, so a body broken inside a step
        // still carries the cursor the follower needs to step over it.
        assert_eq!(
            parse_next_seq(r#"{"taskId":"t1","nextSeq":41,"events":[{"seq":41,"#),
            Some(41)
        );
        assert_eq!(parse_next_seq(r#"{"nextSeq": 7, "events":[]}"#), Some(7));
        assert_eq!(parse_next_seq("<html>proxy error</html>"), None);
        assert_eq!(parse_next_seq(r#"{"events":[]}"#), None);
        assert_eq!(parse_next_seq(r#"{"nextSeq":"nope"}"#), None);
    }

    /// A port nobody is listening on: bind to reserve one, then release it.
    fn dead_base_url() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind for a dead port");
        let port = listener.local_addr().expect("addr").port();
        drop(listener);
        format!("http://127.0.0.1:{port}")
    }

    #[test]
    fn the_give_up_message_names_the_cause_instead_of_guessing() {
        let error = "error sending request";

        let up = give_up_message("t1", Duration::from_secs(300), error, BackendLiveness::Up);
        assert!(up.contains("still answers /actuator/health"), "{up}");
        assert!(up.contains("'agent status t1'"), "{up}");

        // The case that matters: a dead backend must never be described as "may still be
        // running" — that is the instruction that wasted a whole sample.
        let down = give_up_message("t1", Duration::from_secs(300), error, BackendLiveness::Down);
        assert!(down.contains("not serving any more"), "{down}");
        assert!(down.contains("cannot outlive it"), "{down}");
        assert!(!down.contains("may still be running"), "{down}");

        // A probe that proved nothing keeps the old, careful wording.
        let unknown = give_up_message("t1", Duration::from_secs(300), error, BackendLiveness::Unknown);
        assert!(unknown.contains("may still be running"), "{unknown}");
        assert!(unknown.contains("300s"), "{unknown}");
        assert!(unknown.contains(error), "the original error must survive: {unknown}");
    }

    #[tokio::test]
    async fn the_liveness_probe_separates_a_live_server_from_a_dead_one() {
        let client = Client::builder().build().expect("client");

        let up = HttpStub::start(vec![("/actuator/health", 200, r#"{"status":"UP"}"#)]);
        assert_eq!(
            probe_backend_liveness(&client, &up.base_url).await,
            BackendLiveness::Up
        );

        // A starting Spring context answers 503 — still proves a process owns the port.
        let starting = HttpStub::start(vec![("/actuator/health", 503, r#"{"status":"DOWN"}"#)]);
        assert_eq!(
            probe_backend_liveness(&client, &starting.base_url).await,
            BackendLiveness::Up,
            "an HTTP answer of any status means something is listening"
        );

        assert_eq!(
            probe_backend_liveness(&client, &dead_base_url()).await,
            BackendLiveness::Down
        );
    }

    #[tokio::test]
    async fn an_expired_window_reports_a_live_backend_as_live() {
        let stub = HttpStub::start(vec![("/api/commands/t1/events", 500, "boom")]);
        let client = Client::builder().build().expect("client");
        let mut follower = TaskFollower::new("t1", false, false, true);
        follower.first_failure = Some(Instant::now() - TRANSIENT_FAILURE_WINDOW);

        let error = match follower.poll(&client, &stub.base_url).await {
            Err(error) => error,
            Ok(_) => panic!("an expired window must surface the failure"),
        };
        // /actuator/health is unscripted, so it answers 404 — still a live port.
        assert!(error.contains("still answers /actuator/health"), "{error}");
        assert!(!error.contains("not serving any more"), "{error}");
    }

    #[tokio::test]
    async fn an_expired_window_reports_a_dead_backend_as_dead() {
        let client = Client::builder().build().expect("client");
        let mut follower = TaskFollower::new("t1", false, false, true);
        follower.first_failure = Some(Instant::now() - TRANSIENT_FAILURE_WINDOW);

        let error = match follower.poll(&client, &dead_base_url()).await {
            Err(error) => error,
            Ok(_) => panic!("an expired window must surface the failure"),
        };
        assert!(error.contains("not serving any more"), "{error}");
        assert!(
            !error.contains("may still be running"),
            "a dead backend must not be reported as alive: {error}"
        );
    }

    #[tokio::test]
    async fn unparseable_page_narrows_the_page_before_it_retries() {
        let stub = HttpStub::start(vec![
            ("/api/commands/t1/events", 200, "<html>proxy error</html>"),
            (
                "/api/commands/t1/events",
                200,
                r#"{"status":"running","done":false,"nextSeq":2,
                    "events":[{"seq":1,"type":"model.text","text":"hi"},
                              {"seq":2,"type":"tool.call","tool":"coding.read"}]}"#,
            ),
        ]);
        let base_url = stub.base_url.clone();
        let client = Client::builder().build().expect("client");
        // quiet: the narrowing notice is noise in a unit test's output
        let mut follower = TaskFollower::new("t1", false, false, true);

        let first = follower
            .poll(&client, &base_url)
            .await
            .expect("an unparseable page must be recovered from, not propagated");
        assert!(matches!(first, PollOutcome::Running));
        assert_eq!(follower.after, 0, "the cursor must not move on a bad page");
        assert_eq!(
            follower.page_limit,
            EVENTS_PAGE_LIMIT / 2,
            "the page narrows so the offending step can be isolated"
        );
        assert!(
            follower.first_failure.is_none(),
            "a page that may just be too wide is not an outage yet"
        );

        // The poll throttle is wall-clock based; a retry must not be dropped.
        follower.last_poll = None;
        let second = follower
            .poll(&client, &base_url)
            .await
            .expect("a valid page must be accepted after a bad one");
        assert!(matches!(second, PollOutcome::Running));
        assert_eq!(follower.after, 2, "the recovered page advances the cursor");
        assert_eq!(
            follower.page_limit, EVENTS_PAGE_LIMIT,
            "a page that parses restores the requested page size"
        );
        assert!(
            follower.first_failure.is_none(),
            "a good response resets the failure window"
        );

        stub.join();
    }

    #[tokio::test]
    async fn an_unreadable_step_is_skipped_and_following_continues() {
        // One step whose text is a lone surrogate escape — exactly what a backend
        // that truncated a preview inside an emoji serves, and what serde_json
        // rejects with "unexpected end of hex escape" (#620).
        let stub = HttpStub::start(vec![
            (
                "/api/commands/t1/events",
                200,
                r#"{"taskId":"t1","status":"running","done":false,"nextSeq":41,
                    "events":[{"seq":41,"type":"model.text","text":"broken \ud83d"}]}"#,
            ),
            (
                "/api/commands/t1/events",
                200,
                r#"{"status":"running","done":true,"nextSeq":42,
                    "events":[{"seq":42,"type":"task.done"}]}"#,
            ),
        ]);
        let base_url = stub.base_url.clone();
        let client = Client::builder().build().expect("client");
        let mut follower = TaskFollower::new("t1", false, false, true);
        // Already narrowed: the next unreadable page is the offending step itself.
        follower.page_limit = 1;

        let outcome = follower
            .poll(&client, &base_url)
            .await
            .expect("an unreadable step must not stall the live view");
        assert!(matches!(outcome, PollOutcome::Running));
        assert_eq!(
            follower.after, 41,
            "the follower steps over the unreadable step instead of waiting for it"
        );
        assert_eq!(follower.skipped_steps, 1);
        assert_eq!(
            follower.page_limit, EVENTS_PAGE_LIMIT,
            "the page widens again once the bad step is behind it"
        );
        assert!(
            follower.first_failure.is_none(),
            "skipping a step is not a transport failure"
        );

        follower.last_poll = None;
        match follower
            .poll(&client, &base_url)
            .await
            .expect("the following page is fine")
        {
            PollOutcome::Done { status } => assert_eq!(status, "running"),
            PollOutcome::Running => panic!("the task is done"),
        }
        assert_eq!(follower.after, 42);

        stub.join();
    }

    #[tokio::test]
    async fn a_page_without_a_cursor_still_counts_as_an_outage() {
        let stub = HttpStub::start(vec![(
            "/api/commands/t1/events",
            200,
            "<html>proxy error</html>",
        )]);
        let base_url = stub.base_url.clone();
        let client = Client::builder().build().expect("client");
        let mut follower = TaskFollower::new("t1", false, false, true);
        // Nothing left to narrow: a body with no cursor cannot be stepped over.
        follower.page_limit = 1;

        let outcome = follower
            .poll(&client, &base_url)
            .await
            .expect("a transient failure is retried, not propagated");
        assert!(matches!(outcome, PollOutcome::Running));
        assert_eq!(follower.after, 0);
        assert!(
            follower.first_failure.is_some(),
            "a body carrying no cursor is a real outage"
        );

        stub.join();
    }

    #[tokio::test]
    async fn a_follower_that_gave_up_keeps_following_a_running_task() {
        // #620: an error mid-run must not end the step-by-step output of a task
        // the backend still reports as running.
        let stub = HttpStub::start(vec![(
            "/mcp/call-tool",
            200,
            r#"{"status":"running","statusCode":102}"#,
        )]);
        let base_url = stub.base_url.clone();
        let client = Client::builder().build().expect("client");
        let mut repl = Repl::new(&client, &base_url, &json!({}), None);
        repl.current = Some(TaskFollower::new("t1", false, false, true));
        repl.current.as_mut().unwrap().first_failure = Some(Instant::now());

        repl.recover_current().await;

        assert!(repl.current.is_some(), "a running task keeps its follower");
        assert!(
            repl.current.as_ref().unwrap().first_failure.is_none(),
            "the outage window is re-armed so polling resumes"
        );
        assert!(repl.last_task.is_none(), "the task is not released");

        stub.join();
    }

    #[tokio::test]
    async fn a_follower_that_gave_up_keeps_following_when_the_backend_cannot_answer() {
        // Nothing listens on the port: "cannot tell" must not drop a task that
        // may well still be running.
        let client = Client::builder().build().expect("client");
        let mut repl = Repl::new(&client, "http://127.0.0.1:1", &json!({}), None);
        repl.current = Some(TaskFollower::new("t1", false, false, true));
        repl.current.as_mut().unwrap().first_failure = Some(Instant::now());

        repl.recover_current().await;

        assert!(repl.current.is_some());
        assert!(repl.current.as_ref().unwrap().first_failure.is_none());
    }

    #[tokio::test]
    async fn a_follower_that_gave_up_releases_a_task_the_backend_lost() {
        let stub = HttpStub::start(vec![(
            "/mcp/call-tool",
            200,
            r#"{"taskId":"t1","status":"failed","statusCode":404,"isDone":true,
                "message":"No task found with id 't1'."}"#,
        )]);
        let base_url = stub.base_url.clone();
        let client = Client::builder().build().expect("client");
        let mut repl = Repl::new(&client, &base_url, &json!({}), None);
        repl.current = Some(TaskFollower::new("t1", false, false, true));

        repl.recover_current().await;

        assert!(
            repl.current.is_none(),
            "a task the backend lost has nothing left to stream"
        );
        assert_eq!(
            repl.last_task.as_deref(),
            Some("t1"),
            "the id stays remembered for /status"
        );
        assert!(repl.prompt_pending);

        stub.join();
    }

    #[tokio::test]
    async fn a_follower_that_gave_up_completes_a_task_that_finished_meanwhile() {
        let stub = HttpStub::start(vec![
            (
                "/mcp/call-tool",
                200,
                r#"{"status":"done","statusCode":200,"isDone":true}"#,
            ),
            ("/mcp/call-tool", 200, r#"{"message":"Saved 20 rows."}"#),
        ]);
        let base_url = stub.base_url.clone();
        let client = Client::builder().build().expect("client");
        let mut repl = Repl::new(&client, &base_url, &json!({}), None);
        repl.current = Some(TaskFollower::new("t1", false, false, true));

        repl.recover_current().await;

        assert!(repl.current.is_none());
        assert_eq!(
            repl.last_local_stats.as_ref().map(|stats| stats.is_done),
            Some(true),
            "the task's outcome is recorded even when the stream never delivered it"
        );

        stub.join();
    }

    // ---- steering: a typed line while a task runs (#620) --------------------

    /// The regression from issue #620's comment: the session lost its follower,
    /// the user typed an instruction, and the CLI submitted a second task that
    /// queued behind the running one instead of steering it.
    #[tokio::test]
    async fn a_line_for_a_detached_running_task_steers_instead_of_queueing_a_second_task() {
        let stub = HttpStub::start(vec![
            (
                "/mcp/call-tool",
                200,
                r#"{"taskId":"t1","status":"running","statusCode":102,"message":"Agent is working"}"#,
            ),
            (
                "/api/commands/t1/input",
                200,
                r#"{"taskId":"t1","accepted":true,"message":"queued: the agent sees it at its next model round"}"#,
            ),
        ]);
        let base_url = stub.base_url.clone();
        let client = Client::builder().build().expect("client");
        let mut repl = Repl::new(&client, &base_url, &json!({}), None);
        // The follower is gone (the old bug dropped it), the task is not.
        repl.last_task = Some("t1".to_string());
        repl.last_task_seq = 7;

        repl.handle_line("打开真实浏览器访问详情页".to_string())
            .await
            .expect("handling a line never aborts the session");

        let follower = repl
            .current
            .as_ref()
            .expect("steering re-attaches the live view of the running task");
        assert_eq!(follower.task_id, "t1", "the running task was steered");
        assert_eq!(
            follower.after, 7,
            "the live view resumes at the cursor the session stopped at"
        );
        assert!(
            repl.last_local_stats.is_none(),
            "no task was released: nothing was submitted and nothing finished"
        );

        stub.join();
    }

    #[tokio::test]
    async fn a_task_from_a_previous_session_generation_is_not_steered() {
        let client = Client::builder().build().expect("client");
        // Nothing listens: a probe would fail anyway, so reaching the network here
        // would make the assertion pass for the wrong reason.
        let mut repl = Repl::new(&client, "http://127.0.0.1:1", &json!({}), None);
        repl.last_task = Some("t1".to_string());
        repl.new_session();

        assert_eq!(
            repl.running_task().await,
            None,
            "/new asks for a fresh context: a later line is a task, not steering"
        );
    }

    #[tokio::test]
    async fn only_a_positive_status_answer_makes_a_task_steerable() {
        let client = Client::builder().build().expect("client");

        let running = HttpStub::start(vec![(
            "/mcp/call-tool",
            200,
            r#"{"taskId":"t1","status":"running","statusCode":102}"#,
        )]);
        let mut repl = Repl::new(&client, &running.base_url, &json!({}), None);
        repl.last_task = Some("t1".to_string());
        assert_eq!(repl.running_task().await.as_deref(), Some("t1"));
        running.join();

        let done = HttpStub::start(vec![(
            "/mcp/call-tool",
            200,
            r#"{"status":"done","isDone":true,"statusCode":200}"#,
        )]);
        let mut repl = Repl::new(&client, &done.base_url, &json!({}), None);
        repl.last_task = Some("t1".to_string());
        assert_eq!(repl.running_task().await, None, "a finished task is a task");
        done.join();

        // A body the CLI cannot read must not swallow the typed line either: it
        // could be an expired task just as well as an unparseable envelope.
        let broken = HttpStub::start(vec![("/mcp/call-tool", 200, "<html>proxy error</html>")]);
        let mut repl = Repl::new(&client, &broken.base_url, &json!({}), None);
        repl.last_task = Some("t1".to_string());
        assert_eq!(repl.running_task().await, None);
        broken.join();

        let lost = HttpStub::start(vec![(
            "/mcp/call-tool",
            200,
            r#"{"taskId":"t1","status":"failed","statusCode":404,"isDone":true,
                "message":"No task found with id 't1'."}"#,
        )]);
        let mut repl = Repl::new(&client, &lost.base_url, &json!({}), None);
        repl.last_task = Some("t1".to_string());
        assert_eq!(repl.running_task().await, None);
        lost.join();
    }

    #[test]
    fn attaching_never_steals_an_existing_follower() {
        let client = Client::builder().build().expect("client");
        let mut repl = Repl::new(&client, "http://127.0.0.1:1", &json!({}), None);

        repl.attach_if_detached("t1");
        assert_eq!(
            repl.current.as_ref().map(|f| f.task_id.as_str()),
            Some("t1")
        );

        // A different task must not replace the follower of the live one.
        repl.attach_if_detached("t2");
        assert_eq!(
            repl.current.as_ref().map(|f| f.task_id.as_str()),
            Some("t1"),
            "the follower of a task being followed is never replaced"
        );
    }

    #[tokio::test]
    async fn a_number_picks_a_suggested_next_action() {
        let client = Client::builder().build().expect("client");
        let mut repl = Repl::new(&client, "http://127.0.0.1:1", &json!({}), None);
        // Three offers, the last one a command that needs no backend: the point here
        // is the selection path, not what the prediction chose.
        repl.next_actions = vec![
            NextAction {
                label: "review the change".to_string(),
                command: "Review the change".to_string(),
            },
            NextAction {
                label: "run the tests".to_string(),
                command: "Run the tests".to_string(),
            },
            NextAction {
                label: "start a fresh session".to_string(),
                command: "/new".to_string(),
            },
        ];

        repl.handle_line("3".to_string())
            .await
            .expect("a choice never aborts the session");

        assert_eq!(repl.generation, 1, "choice 3 runs /new");
        assert!(
            repl.next_actions.is_empty(),
            "an executed choice clears the block"
        );
    }

    #[tokio::test]
    async fn a_number_outside_the_menu_is_not_a_choice() {
        let client = Client::builder().build().expect("client");
        // Nothing listens: the submission fails, which the session reports and
        // survives. The menu must be gone either way, and the generation unchanged.
        let mut repl = Repl::new(&client, "http://127.0.0.1:1", &json!({}), None);
        repl.next_actions = vec![
            NextAction {
                label: "review the change".to_string(),
                command: "Review the change".to_string(),
            },
            NextAction {
                label: "run the tests".to_string(),
                command: "Run the tests".to_string(),
            },
        ];

        repl.handle_line("9".to_string())
            .await
            .expect("a failed submission never aborts the session");

        assert_eq!(repl.generation, 0, "'9' is a task, not a choice");
        assert!(
            repl.next_actions.is_empty(),
            "typed input supersedes the suggestions"
        );
    }

    #[test]
    fn a_resume_payload_carries_the_checkpoint_and_the_chosen_budget() {
        let client = Client::builder().build().expect("client");
        let repl = Repl::new(
            &client,
            "http://localhost:1",
            &json!({ "tokenBudget": 2_000_000 }),
            None,
        );

        let payload = repl.resume_payload("task-1", Some(10_000_000));
        assert_eq!(payload["resumeTaskId"], "task-1");
        assert_eq!(payload["tokenBudget"], 10_000_000);
        assert_eq!(payload["engine"], "cli");

        // No explicit budget keeps the session's `--token-budget`.
        let payload = repl.resume_payload("task-1", None);
        assert_eq!(payload["resumeTaskId"], "task-1");
        assert_eq!(payload["tokenBudget"], 2_000_000);
    }

    /// Arrow keys reach a Unix cooked terminal as raw CSI sequences; they must
    /// never become part of the prompt text sent to the backend.
    #[test]
    fn sanitize_stdin_line_strips_arrow_key_sequences() {
        assert_eq!(
            sanitize_stdin_line("open https://example.com\u{1b}[D\u{1b}[A\u{1b}[B\u{1b}[C"),
            "open https://example.com"
        );
        // Parameterized CSI (Ctrl+Right, Delete) is consumed whole.
        assert_eq!(sanitize_stdin_line("ab\u{1b}[1;5Ccd\u{1b}[3~e"), "abcde");
    }

    /// Ctrl+Space emits NUL, and bracketed paste wraps text in its own markers;
    /// neither belongs in the user's message.
    #[test]
    fn sanitize_stdin_line_strips_nul_and_paste_markers() {
        // Ctrl+Space arrives as NUL. Turn it into a space so a pasted line
        // keeps its word boundary instead of gluing the neighbours together;
        // DEL is still dropped outright.
        assert_eq!(
            sanitize_stdin_line("hello\u{0}()\u{7f}world"),
            "hello ()world"
        );
        assert_eq!(
            sanitize_stdin_line("\u{1b}[200~pasted text\u{1b}[201~"),
            "pasted text"
        );
    }

    /// F1–F4, keypad keys and Alt+key combinations are shorter escapes too.
    #[test]
    fn sanitize_stdin_line_strips_ss3_and_alt_sequences() {
        assert_eq!(sanitize_stdin_line("a\u{1b}OPb\u{1b}vc"), "abc");
    }

    /// A line made only of terminal noise collapses to nothing, so the
    /// interactive loop's emptiness check drops it instead of sending it.
    #[test]
    fn sanitize_stdin_line_drops_line_made_only_of_noise() {
        assert_eq!(sanitize_stdin_line("\u{1b}[D\u{1b}[A\u{1b}[B\u{1b}[C"), "");
        assert!(sanitize_stdin_line("\u{0}\u{1b}[200~\u{1b}[201~")
            .trim()
            .is_empty());
    }

    /// Ordinary text — including non-ASCII and literal tabs — is untouched.
    #[test]
    fn sanitize_stdin_line_keeps_plain_text() {
        assert_eq!(
            sanitize_stdin_line("写个测试 ✅ café\tok"),
            "写个测试 ✅ café\tok"
        );
    }
    /// OSC titles and DCS/APC payloads are string-valued escapes: dropping only
    /// the introducer leaked their payload (`0;title`) into the prompt.
    #[test]
    fn sanitize_stdin_line_strips_string_escapes() {
        assert_eq!(
            sanitize_stdin_line("\u{1b}]0;window title\u{7}hello"),
            "hello"
        );
        assert_eq!(sanitize_stdin_line("a\u{1b}]2;title\u{1b}\\b"), "ab");
        assert_eq!(sanitize_stdin_line("a\u{1b}P1;2;3q\u{1b}\\b"), "ab");
        assert_eq!(sanitize_stdin_line("a\u{1b}_payload\u{1b}\\b"), "ab");
        // An unterminated string is dropped to the end of the line.
        assert_eq!(sanitize_stdin_line("a\u{1b}]0;unterminated"), "a");
    }

    /// Terminals may send the 8-bit C1 spelling of the same escapes.
    #[test]
    fn sanitize_stdin_line_strips_c1_escapes() {
        assert_eq!(sanitize_stdin_line("a\u{9b}Db"), "ab");
        assert_eq!(sanitize_stdin_line("a\u{9d}0;title\u{9c}b"), "ab");
        assert_eq!(sanitize_stdin_line("a\u{90}payload\u{9c}b"), "ab");
    }

    /// Invalid UTF-8 used to end the stdin reader thread; lossy decoding plus
    /// dropping U+FFFD keeps the session alive and only loses the bad byte.
    #[test]
    fn sanitize_stdin_bytes_drops_invalid_utf8() {
        assert_eq!(sanitize_stdin_bytes(b"caf\xe9 ok\n"), "caf ok");
        assert_eq!(sanitize_stdin_bytes(b"a\xffb\r\n"), "ab");
    }

    /// Task text keeps its line structure but loses terminal noise; both the
    /// interactive and the one-shot submission paths use this.
    #[test]
    fn sanitize_task_text_keeps_newlines_and_drops_escapes() {
        assert_eq!(
            sanitize_task_text("  first line\u{1b}[A\nsecond\u{1b}]0;title\u{7} line  "),
            "first line\nsecond line"
        );
        assert_eq!(sanitize_task_text("\u{1b}[A\n\u{0}"), "");
    }

    /// The curated `/model` picker lists are shared with the web console: each provider's
    /// first entry must be its providers.json `defaultModel`, and retired generations stay
    /// out so the picker never offers a model the vendor has stopped selling.
    #[test]
    fn provider_model_lists_start_at_the_backend_default() {
        for (provider, default_model) in [
            ("deepseek", "deepseek-flash"),
            ("openrouter", "openai/gpt-6.1-sol"),
            ("openai", "gpt-6.1-sol"),
            ("anthropic", "claude-sonnet-5.5"),
            ("moonshot", "kimi-k3.1-pro"),
            ("volcengine", "doubao-seed-2-1-pro-260915"),
            ("bailian", "qwen3.8-max"),
            ("zhipu", "glm-5.3"),
            ("gemini", "gemini-3.8-flash"),
            ("mistral", "mistral-large-4"),
            ("xai", "grok-4.5"),
            ("groq", "openai/gpt-oss-120b"),
        ] {
            let models = Repl::provider_models(provider);
            assert!(!models.is_empty(), "{provider} needs at least one model");
            assert_eq!(
                models.first().copied(),
                Some(default_model),
                "{provider} must start at its backend default"
            );
        }

        let retired = [
            "deepseek-v3", "deepseek-reasoner", "gpt-4o", "claude-sonnet-4",
            "kimi-k2", "glm-4", "gemini-3.0", "-latest",
        ];
        for provider in [
            "deepseek", "openrouter", "openai", "anthropic", "moonshot", "volcengine",
            "bailian", "zhipu", "gemini", "mistral", "xai", "groq",
        ] {
            for model in Repl::provider_models(provider) {
                for legacy in retired {
                    assert!(
                        !model.contains(legacy),
                        "{provider}/{model} is a retired model and must not be offered"
                    );
                }
            }
        }
    }
}
