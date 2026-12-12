# agent-answer-pending-question

This scenario verifies the operator channel of a running agent task: a run that
needs something only a human knows calls `system.askUser`, parks inside the tool,
and is unblocked by `agent answer`. It confirms that the park is visible (it is
*not* a lifecycle state), that an answer is delivered to the live question, that a
late answer cannot land on a newer question, and that an unanswered question is
not a task failure.

If no LLM API key is configured the submitted run fails with
`failed (<code>)` instead of asking — record that as a usability finding, do not
assert on the rest of the scenario.

1. Submit a task whose prompt forces a decision the run cannot make on its own
   and tells it not to guess:

   ```
   agent run "Two cities match the request. Call system.askUser to ask me which one to use — do not pick one yourself. Then report the answer you received and stop."
   ```

   Note the task ID printed after "Task submitted:".

2. Poll `agent status <task-id>` once every 3-5 seconds. Verify, while the run is
   parked:
   - The lifecycle status word stays `running` — waiting on an operator is not a
     status of its own.
   - The envelope carries `pendingQuestion` with `questionId`, `question`,
     `options`, `allowFreeText`.
   - The human output prints one `⏸ waiting for you: 1 question` line, then a
     `  question: ...` line, then the command that unblocks it:
     `  answer: agent answer <task-id> --question-id <qid> "<text>"`.
   - `agent run --wait` / `--follow` print the same block once when the park starts
     (the question id changed), not on every poll of the same question.

3. Record the live `questionId` as `QID`. Then answer with a deliberately stale
   id:

   ```
   agent answer <task-id> --question-id stale-$QID "Shanghai"
   ```

   Verify:
   - The command fails loudly (non-zero exit) with a message naming the refusal
     (`HTTP 409`), not a silent success.
   - `agent status <task-id>` still shows the same `pendingQuestion` — the answer
     was not delivered to it.

4. Answer the live question:

   ```
   agent answer <task-id> --question-id $QID "Shanghai"
   ```

   Verify:
   - The command exits with code 0.
   - The output is `✅ Answer delivered to agent task <task-id> (question <QID>).`
   - `--json` mode (re-run on a fresh question) reports `answered`, `task_id` and
     `question_id`.

5. Run `agent status <task-id>` again. Verify:
   - `pendingQuestion` is gone and the `⏸ waiting for you` block is not printed.
   - The run resumes on its own (it is no longer blocked) and reaches a terminal
     state: `completed`, or `failed (<code>)` when no LLM key is configured.

6. Run `agent result <task-id>`. Verify the result is not `null` and reflects what
   the run did with the answer (the summary refers to the chosen city, or states
   the failure reason).

7. Argument validation. Verify both forms fail with a clear message and a non-zero
   exit code, instead of posting an empty answer:
   - `agent answer <task-id>` — answer text is required.
   - `agent answer "" Shanghai` — task ID is required.

8. An unanswered question is not a failure. With
   `browser4.agent.askUser.defaultTimeoutSeconds` lowered to `20` on the backend,
   submit the task from step 1 again and do **not** answer it. Verify:
   - The run stays `running` / `⏸ waiting for you: 1 question` until the timeout.
   - After the timeout the run continues (the tool result is
     `not answered: timeout`), and the task is not marked `failed` because of the
     unanswered question.

9. Only one question may be pending per task: ask a run to call `system.askUser`
   twice in a row without an answer in between. Verify the second call is rejected
   (the cross-check is visible in the run's tool trace), not queued behind the
   first.

## Acceptance

- A parked run is observable as `running` + `pendingQuestion` + one
  `⏸ waiting for you` line that names `agent answer <task-id> --question-id <qid>`.
- A stale `--question-id` is refused (409) and does not consume the live question.
- A matching answer is delivered, the question clears, and the run resumes.
- `agent answer` never posts an empty task id or an empty answer.
- A timeout ends the park without failing the task, and a second `askUser` on a
  task that already has one pending is rejected.
