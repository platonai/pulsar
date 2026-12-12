//! The client-side "the run is waiting for a human" projection.
//!
//! Two different channels block a run on an operator, and they are served by two different
//! endpoints: `system.askUser` rides the command status envelope (`pendingQuestion`) while
//! operator approvals live behind `GET /api/agent/{id}/access`. Each surface used to name at
//! most one of them, so a run parked on an approval read as "running" to `agent status` and a
//! run parked on a question was invisible to the panel's approval check.
//!
//! This module folds both reads into one read-only view for the CLI (`agent status`,
//! `agent run --wait` / `--follow`) and for the supervise panel. It deliberately does not
//! touch the backend contract: the two sources stay separate on the wire, and answering still
//! goes through `POST /api/commands/{id}/answer` / the access decision endpoints. A question
//! answer is not an authorization, so the two operations keep their own commands.

use serde_json::Value;

/// The question a run is blocked on (`system.askUser`, from the status envelope).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WaitingQuestion {
    pub question_id: String,
    pub question: String,
    pub options: Vec<String>,
}

/// One pending operator approval (`GET /api/agent/{id}/access`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WaitingApproval {
    pub request_id: String,
}

/// What a run is currently waiting on, from both channels.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WaitingView {
    pub question: Option<WaitingQuestion>,
    /// Pending approvals, sorted by request id so the summary is stable across polls.
    pub approvals: Vec<WaitingApproval>,
}

impl WaitingView {
    /// Read the status envelope and (optionally) the access view into one projection.
    ///
    /// A missing or unreadable source is treated as "nothing from that channel": a display
    /// convenience must never turn a slow or older endpoint into an error.
    pub(crate) fn parse(status_body: &str, access_body: Option<&str>) -> Self {
        let mut view = WaitingView::default();
        if let Ok(status) = serde_json::from_str::<Value>(status_body.trim()) {
            if let Some(question) = status.get("pendingQuestion").filter(|v| v.is_object()) {
                view.question = Some(WaitingQuestion {
                    question_id: string_of(question, "questionId"),
                    question: string_of(question, "question"),
                    options: question
                        .get("options")
                        .and_then(Value::as_array)
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(|item| item.as_str())
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default(),
                });
            }
        }
        if let Some(body) = access_body {
            if let Ok(access) = serde_json::from_str::<Value>(body.trim()) {
                view.approvals = access
                    .get("pending")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| {
                                let request_id = string_of(item, "requestId");
                                (!request_id.is_empty())
                                    .then_some(WaitingApproval { request_id })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                view.approvals.sort_by(|a, b| a.request_id.cmp(&b.request_id));
            }
        }
        view
    }

    /// True when the run is not blocked on an operator.
    pub(crate) fn is_idle(&self) -> bool {
        self.question.is_none() && self.approvals.is_empty()
    }

    /// Identity of the wait: question id plus the pending request ids.
    ///
    /// Polling surfaces print the summary only when this changes, so a long wait shows one
    /// line per question/decision instead of one per poll.
    pub(crate) fn signature(&self) -> String {
        let question = self
            .question
            .as_ref()
            .map(|question| question.question_id.as_str())
            .unwrap_or("-");
        let approvals = self
            .approvals
            .iter()
            .map(|approval| approval.request_id.as_str())
            .collect::<Vec<_>>()
            .join(",");
        format!("{question}|{approvals}")
    }

    /// `1 question, 2 pending approvals` — the counts only, in a stable order.
    pub(crate) fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.question.is_some() {
            parts.push("1 question".to_string());
        }
        let approvals = self.approvals.len();
        if approvals > 0 {
            let noun = if approvals == 1 {
                "pending approval"
            } else {
                "pending approvals"
            };
            parts.push(format!("{approvals} {noun}"));
        }
        parts.join(", ")
    }

    /// The commands that unblock the run, on one line.
    pub(crate) fn actions(&self, task_id: &str) -> String {
        let mut parts = Vec::new();
        if let Some(question) = &self.question {
            parts.push(format!(
                "answer: agent answer {task_id} --question-id {} \"<text>\"",
                question.question_id
            ));
        }
        if let Some(first) = self.approvals.first() {
            let mut approve = format!("approve: /approve {} in `agent run -i`", first.request_id);
            if self.approvals.len() > 1 {
                approve.push_str(&format!(" (+{} more)", self.approvals.len() - 1));
            }
            parts.push(approve);
        }
        parts.join(" · ")
    }

    /// The lines `agent status` / `--wait` / `--follow` print; empty while idle.
    pub(crate) fn lines(&self, task_id: &str) -> Vec<String> {
        if self.is_idle() {
            return Vec::new();
        }
        let mut lines = vec![format!("⏸ waiting for you: {}", self.summary())];
        if let Some(question) = &self.question {
            let mut detail = format!("  question: {}", single_line(&question.question, 300));
            if !question.options.is_empty() {
                detail.push_str(&format!(" [options: {}]", question.options.join(" | ")));
            }
            lines.push(detail);
        }
        lines.push(format!("  {}", self.actions(task_id)));
        lines
    }
}

/// True when the status envelope reports a run that cannot be answered any more.
///
/// A finished task keeps its last access snapshot for reading (approve/deny already refuse
/// it), so folding both channels without this check would report a dead run as "waiting".
pub(crate) fn is_terminal(status_body: &str) -> bool {
    let Ok(status) = serde_json::from_str::<Value>(status_body.trim()) else {
        return false;
    };
    matches!(
        status
            .get("status")
            .and_then(Value::as_str)
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("done" | "failed" | "cancelled")
    )
}

fn string_of(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Collapse whitespace and cap the text so one model-authored question cannot wrap the
/// terminal (the raw payload still carries the verbatim text).
fn single_line(text: &str, max: usize) -> String {
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.chars().count() <= max {
        return single;
    }
    let mut out: String = single.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(question_id: &str, text: &str, options: &str) -> String {
        format!(
            r#"{{"taskId":"t1","status":"running","pendingQuestion":{{"questionId":"{question_id}","question":"{text}","options":[{options}],"allowFreeText":true}}}}"#
        )
    }

    fn access(request_ids: &[&str]) -> String {
        let pending = request_ids
            .iter()
            .map(|id| format!(r#"{{"requestId":"{id}","effect":"fs.write","target":"src"}}"#))
            .collect::<Vec<_>>()
            .join(",");
        format!(r#"{{"taskId":"t1","state":"pending","pending":[{pending}],"grants":[]}}"#)
    }

    #[test]
    fn both_channels_are_folded_into_one_summary() {
        let view = WaitingView::parse(
            &status("q-1", "Which city?", r#""Beijing","Shanghai""#),
            Some(&access(&["req-2", "req-1"])),
        );

        assert_eq!(view.summary(), "1 question, 2 pending approvals");
        assert_eq!(
            view.actions("t1"),
            "answer: agent answer t1 --question-id q-1 \"<text>\" · \
             approve: /approve req-1 in `agent run -i` (+1 more)"
        );
        let lines = view.lines("t1");
        assert_eq!(lines[0], "⏸ waiting for you: 1 question, 2 pending approvals");
        assert_eq!(lines[1], "  question: Which city? [options: Beijing | Shanghai]");
        assert!(lines[2].contains("agent answer t1 --question-id q-1"), "{lines:?}");
        assert!(lines[2].contains("/approve req-1"), "{lines:?}");
    }

    #[test]
    fn a_question_alone_names_the_answer_command() {
        let view = WaitingView::parse(&status("q-9", "Which one?    The first? ", ""), None);

        assert_eq!(view.summary(), "1 question");
        let lines = view.lines("t1");
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1], "  question: Which one? The first?");
        assert!(lines[2].starts_with("  answer: agent answer t1 --question-id q-9"), "{lines:?}");
    }

    #[test]
    fn approvals_alone_name_the_approve_command() {
        let view = WaitingView::parse("{}", Some(&access(&["req-7"])));

        assert_eq!(view.summary(), "1 pending approval");
        let lines = view.lines("t1");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "⏸ waiting for you: 1 pending approval");
        assert_eq!(lines[1], "  approve: /approve req-7 in `agent run -i`");
    }

    #[test]
    fn idle_and_unreadable_sources_render_nothing() {
        assert!(WaitingView::parse("{}", None).is_idle());
        assert!(WaitingView::parse("not json", Some("also not json")).is_idle());
        assert!(WaitingView::parse("{}", Some(r#"{"pending":[]}"#)).is_idle());
        assert!(WaitingView::parse("{}", None).lines("t1").is_empty());
        assert!(WaitingView::parse("{}", None).summary().is_empty());
    }

    #[test]
    fn the_signature_changes_only_with_the_waiting_items() {
        let first = WaitingView::parse(&status("q-1", "Which city?", ""), Some(&access(&["req-1"])));
        let same = WaitingView::parse(&status("q-1", "Which city?", ""), Some(&access(&["req-1"])));
        let next_question = WaitingView::parse(&status("q-2", "Which city?", ""), Some(&access(&["req-1"])));
        let resolved = WaitingView::parse(&status("q-1", "Which city?", ""), Some(&access(&[])));

        assert_eq!(first.signature(), same.signature(), "a repeated poll must not re-announce");
        assert_ne!(first.signature(), next_question.signature());
        assert_ne!(first.signature(), resolved.signature());
    }

    #[test]
    fn a_terminal_run_is_never_reported_as_waiting() {
        assert!(is_terminal(r#"{"status":"done"}"#));
        assert!(is_terminal(r#"{"status":"FAILED"}"#));
        assert!(is_terminal(r#"{"status":"cancelled"}"#));
        assert!(!is_terminal(r#"{"status":"running"}"#));
        assert!(!is_terminal(r#"{"status":"queued"}"#));
        assert!(!is_terminal("not json"));
    }

    #[test]
    fn a_long_question_is_capped_to_one_line() {
        let long = "x".repeat(400);
        let view = WaitingView::parse(&format!(
            r#"{{"pendingQuestion":{{"questionId":"q-1","question":"{long}"}}}}"#
        ), None);
        let text = view.lines("t1").remove(1);

        assert!(
            text.chars().count() < 320,
            "the detail line must stay bounded: {} chars",
            text.chars().count()
        );
        assert!(text.ends_with('…'), "{text}");
    }
}
