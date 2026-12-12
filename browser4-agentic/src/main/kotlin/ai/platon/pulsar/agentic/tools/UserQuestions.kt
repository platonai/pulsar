package ai.platon.pulsar.agentic.tools

import ai.platon.pulsar.common.getLogger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.withTimeoutOrNull
import java.time.Instant
import java.util.UUID

/** Lifecycle of one question asked by a running task. */
enum class QuestionState { PENDING, ANSWERED, EXPIRED, CANCELLED }

/** The channel an answer arrived through, recorded on the answered step. */
enum class AnswerSource { CLI, WEB, MCP, TEST }

/**
 * One question the agent is waiting on, as an operator surface reads it.
 *
 * @property questionId correlation id of the question (`system.askUser` generates it)
 * @property question the model's question, verbatim
 * @property options the allowed choices when the question is a multiple-choice one
 * @property allowFreeText whether an answer may be anything other than [options]
 * @property askedAt when the question was asked
 * @property expiresAt when an unanswered question expires, or `null` for no deadline
 */
data class PendingQuestion(
    val questionId: String,
    val question: String,
    val options: List<String> = emptyList(),
    val allowFreeText: Boolean = true,
    val askedAt: Instant = Instant.now(),
    val expiresAt: Instant? = null,
)

/**
 * The outcome of a question.
 *
 * `state=PENDING` is never returned to the asking tool — it waits. `reason` names why an
 * unanswered question ended (`timeout`, `task cancelled`, `server restart`).
 */
data class UserQuestionResult(
    val questionId: String,
    val state: QuestionState,
    val answer: String? = null,
    val reason: String? = null,
)

/** The three steps a question adds to a task's log. */
enum class UserQuestionEventType { ASKED, ANSWERED, EXPIRED }

/**
 * One question-queue change, reported to the runner's observer so it becomes a step of the
 * task's own stream (the same shape as [ai.platon.pulsar.coding.AccessApprovalEvent]).
 */
data class UserQuestionEvent(
    val type: UserQuestionEventType,
    val taskId: String,
    val questionId: String,
    val question: String? = null,
    val options: List<String> = emptyList(),
    val allowFreeText: Boolean = true,
    val askedAt: Instant = Instant.now(),
    val expiresAt: Instant? = null,
    val answer: String? = null,
    val source: AnswerSource? = null,
    val reason: String? = null,
)

/** Why [UserQuestions.answer] did or did not deliver an answer. */
enum class AnswerStatus { ANSWERED, NO_PENDING, QUESTION_MISMATCH, INVALID_OPTION }

/**
 * One answer attempt and the question it targeted.
 *
 * @property status what happened
 * @property question the pending question the attempt targeted (`null` when there was none)
 * @property result the completed result, when the answer was accepted
 */
data class AnswerAttempt(
    val status: AnswerStatus,
    val question: PendingQuestion? = null,
    val result: UserQuestionResult? = null,
)

/**
 * The question queue of one agent task: the `system.askUser` tool blocks here until an
 * operator answers it, it times out, or the task ends.
 *
 * The design mirrors [ai.platon.pulsar.coding.AccessApprovals]: one queue per task, one
 * observer that turns queue changes into steps of the task's log, and a snapshot read by
 * `command.status` / `agent status`. Only ONE question may be active per task — a second
 * `ask` is rejected instead of queued, because the model can only wait on one answer at a
 * time and a queue would silently change which question the operator is answering.
 *
 * @param taskId the task the queue belongs to
 */
class UserQuestions(val taskId: String) {

    private val logger = getLogger(UserQuestions::class)

    private val lock = Any()

    /** The single active question, or `null` when nothing is being asked. */
    private var pendingQuestion: PendingQuestion? = null

    /** The waiter [ask] blocks on; completed exactly once by [answer] or an expiry. */
    private var waiter: CompletableDeferred<UserQuestionResult>? = null

    /**
     * Called on every queue change (asked / answered / expired). The runner installs it so
     * the change becomes a step of the task's own stream; `null` keeps the queue silent.
     */
    @Volatile
    var observer: ((UserQuestionEvent) -> Unit)? = null

    /** The active question, or `null` when the agent is not waiting on one. */
    fun pending(): PendingQuestion? = synchronized(lock) { pendingQuestion }

    /**
     * Ask [question] and block until it is answered, expires, or the task ends.
     *
     * @param question the model's question
     * @param options allowed choices for a multiple-choice question
     * @param allowFreeText whether an answer other than an option is accepted
     * @param timeoutSeconds deadline in seconds (`null` or `<= 0` = no deadline)
     * @return the answer or the reason it was not answered
     * @throws IllegalStateException when another question is already pending — the caller
     *   reports that as `rejected: a question is already pending`
     */
    suspend fun ask(
        question: String,
        options: List<String> = emptyList(),
        allowFreeText: Boolean = true,
        timeoutSeconds: Int? = null,
    ): UserQuestionResult {
        val (asked, deferred) = synchronized(lock) {
            check(pendingQuestion == null) { ALREADY_PENDING }
            val now = Instant.now()
            val expiresAt = timeoutSeconds?.takeIf { it > 0 }?.let { now.plusSeconds(it.toLong()) }
            val pending = PendingQuestion(
                questionId = UUID.randomUUID().toString(),
                question = question.trim(),
                options = options.map { it.trim() }.filter { it.isNotEmpty() },
                allowFreeText = allowFreeText,
                askedAt = now,
                expiresAt = expiresAt,
            )
            val waiter = CompletableDeferred<UserQuestionResult>()
            pendingQuestion = pending
            this.waiter = waiter
            // Report ASKED while still holding the lock: a fast REST answer would otherwise
            // be able to publish ANSWERED first, leaving a viewer with a stale "waiting"
            // state for a question that was already answered.
            notify(
                UserQuestionEvent(
                    type = UserQuestionEventType.ASKED,
                    taskId = taskId,
                    questionId = pending.questionId,
                    question = pending.question,
                    options = pending.options,
                    allowFreeText = pending.allowFreeText,
                    askedAt = pending.askedAt,
                    expiresAt = pending.expiresAt,
                )
            )
            pending to waiter
        }

        val deadlineMillis = asked.expiresAt?.let { java.time.Duration.between(Instant.now(), it).toMillis() }
        if (deadlineMillis == null) {
            return deferred.await()
        }
        val answered = withTimeoutOrNull(deadlineMillis.coerceAtLeast(0L)) { deferred.await() }
        // The answer may have won the race against the deadline: if the deferred completed,
        // report the answer instead of expiring a question somebody just answered.
        return answered ?: if (deferred.isCompleted) deferred.await() else expirePending(REASON_TIMEOUT)
    }

    /**
     * Deliver [text] as the answer to [questionId].
     *
     * @param questionId the question the answer targets; blank/`null` accepts the single
     *   active question (a caller that only has the task id)
     * @param text the answer, trimmed; must not be blank
     * @param source the channel the answer arrived through
     */
    fun answer(questionId: String?, text: String, source: AnswerSource = AnswerSource.MCP): AnswerAttempt {
        val answer = text.trim()
        val (question, deferred, result) = synchronized(lock) {
            val pending = pendingQuestion ?: return AnswerAttempt(AnswerStatus.NO_PENDING)
            if (!questionId.isNullOrBlank() && questionId != pending.questionId) {
                return AnswerAttempt(AnswerStatus.QUESTION_MISMATCH, pending)
            }
            if (!pending.allowFreeText && pending.options.isNotEmpty() && answer !in pending.options) {
                return AnswerAttempt(AnswerStatus.INVALID_OPTION, pending)
            }
            pendingQuestion = null
            val waiter = this.waiter
            this.waiter = null
            val result = UserQuestionResult(pending.questionId, QuestionState.ANSWERED, answer)
            // Publish ANSWERED before releasing the asking tool: the model can otherwise ask
            // a second question the instant it resumes, and an ANSWERED step recorded after
            // that ASKED step would clear the wrong `pendingQuestion`.
            notify(
                UserQuestionEvent(
                    type = UserQuestionEventType.ANSWERED,
                    taskId = taskId,
                    questionId = pending.questionId,
                    answer = answer,
                    source = source,
                )
            )
            Triple(pending, waiter, result)
        }

        deferred?.complete(result)
        logger.info("Question {} of task {} answered through {}", question.questionId, taskId, source)
        return AnswerAttempt(AnswerStatus.ANSWERED, question, result)
    }

    /**
     * End the active question without an answer.
     *
     * Used by the timeout path and when the task reaches a terminal state. The asking tool
     * then reports `not answered: <reason>` instead of failing the task.
     *
     * @param reason `timeout`, `task cancelled`, `server restart`
     * @return the result handed back to the asking tool
     */
    fun expirePending(reason: String = REASON_TIMEOUT): UserQuestionResult {
        val (deferred, result) = synchronized(lock) {
            val pending = pendingQuestion
                ?: return UserQuestionResult("", QuestionState.EXPIRED, null, reason)
            pendingQuestion = null
            val waiter = this.waiter
            this.waiter = null
            val state =
                if (reason == REASON_TASK_CANCELLED) QuestionState.CANCELLED else QuestionState.EXPIRED
            val result = UserQuestionResult(pending.questionId, state, null, reason)
            // Same ordering rule as [answer]: the expiry step is recorded before the asking
            // tool resumes and possibly asks again.
            notify(
                UserQuestionEvent(
                    type = UserQuestionEventType.EXPIRED,
                    taskId = taskId,
                    questionId = pending.questionId,
                    question = pending.question,
                    reason = reason,
                )
            )
            waiter to result
        }

        deferred?.complete(result)
        return result
    }

    private fun notify(event: UserQuestionEvent) {
        runCatching { observer?.invoke(event) }
            .onFailure { error -> logger.warn("Reporting a question event failed: {}", error.message) }
    }

    companion object {
        /** Rejection message of a second concurrent question. */
        const val ALREADY_PENDING = "a question is already pending"

        const val REASON_TIMEOUT = "timeout"
        const val REASON_TASK_CANCELLED = "task cancelled"
        const val REASON_SERVER_RESTART = "server restart"
    }
}
