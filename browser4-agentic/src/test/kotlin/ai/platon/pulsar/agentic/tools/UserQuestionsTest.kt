package ai.platon.pulsar.agentic.tools

import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test

/**
 * The per-task question queue behind `system.askUser`: a blocking ask, exactly one active
 * question, an answer that resumes the ask, and a timeout that returns "not answered"
 * instead of failing the task.
 */
@DisplayName("User question queue")
class UserQuestionsTest {

    private suspend fun awaitPending(questions: UserQuestions): PendingQuestion =
        withTimeout(2_000) {
            var pending = questions.pending()
            while (pending == null) {
                delay(1)
                pending = questions.pending()
            }
            pending
        }

    @Test
    @DisplayName("an answer resumes the asking tool")
    fun answerResumesAsk() = runBlocking {
        val questions = UserQuestions("task-1")
        val events = mutableListOf<UserQuestionEvent>()
        questions.observer = { events += it }

        val asked = async { questions.ask("Which city?") }
        val pending = awaitPending(questions)

        val attempt = questions.answer(pending.questionId, " Shanghai ", AnswerSource.CLI)

        assertEquals(AnswerStatus.ANSWERED, attempt.status)
        val result = asked.await()
        assertEquals(QuestionState.ANSWERED, result.state)
        assertEquals("Shanghai", result.answer)
        assertNull(questions.pending(), "the queue is empty again")
        assertEquals(
            listOf(UserQuestionEventType.ASKED, UserQuestionEventType.ANSWERED),
            events.map { it.type },
        )
        assertEquals("Shanghai", events.last().answer)
        assertEquals(AnswerSource.CLI, events.last().source)
    }

    @Test
    @DisplayName("a timeout returns EXPIRED instead of failing the task")
    fun timeoutExpires() = runBlocking {
        val questions = UserQuestions("task-1")
        val result = questions.ask("Which city?", timeoutSeconds = 1)

        assertEquals(QuestionState.EXPIRED, result.state)
        assertEquals(UserQuestions.REASON_TIMEOUT, result.reason)
        assertNull(questions.pending())
    }

    @Test
    @DisplayName("only one question may be active per task")
    fun secondQuestionIsRejected() = runBlocking {
        val questions = UserQuestions("task-1")
        val first = async { questions.ask("Which city?") }
        val pending = awaitPending(questions)

        val error = assertThrows(IllegalStateException::class.java) {
            runBlocking { questions.ask("Which date?") }
            Unit
        }
        assertEquals(UserQuestions.ALREADY_PENDING, error.message)

        questions.answer(pending.questionId, "Paris")
        assertEquals(QuestionState.ANSWERED, first.await().state)
    }

    @Test
    @DisplayName("an answer for another question is refused, not delivered to the wrong one")
    fun mismatchedQuestionIdIsRefused() = runBlocking {
        val questions = UserQuestions("task-1")
        val asked = async { questions.ask("Which city?") }
        val pending = awaitPending(questions)

        val attempt = questions.answer("another-question", "Paris")

        assertEquals(AnswerStatus.QUESTION_MISMATCH, attempt.status)
        assertNotNull(questions.pending(), "the real question is still waiting")

        questions.answer(pending.questionId, "Paris")
        assertEquals(QuestionState.ANSWERED, asked.await().state)
    }

    @Test
    @DisplayName("a choice question rejects free text")
    fun choiceQuestionRejectsFreeText() = runBlocking {
        val questions = UserQuestions("task-1")
        val asked = async {
            questions.ask("Which city?", options = listOf("Paris", "Shanghai"), allowFreeText = false)
        }
        val pending = awaitPending(questions)

        assertEquals(
            AnswerStatus.INVALID_OPTION,
            questions.answer(pending.questionId, "Berlin").status,
        )
        assertEquals(AnswerStatus.ANSWERED, questions.answer(pending.questionId, "Paris").status)
        assertEquals("Paris", asked.await().answer)
    }

    @Test
    @DisplayName("a task that ends cancels its question")
    fun expirePendingCancelsAsk() = runBlocking {
        val questions = UserQuestions("task-1")
        val asked = async { questions.ask("Which city?") }
        awaitPending(questions)

        val result = questions.expirePending(UserQuestions.REASON_TASK_CANCELLED)

        assertEquals(QuestionState.CANCELLED, result.state)
        assertEquals(UserQuestions.REASON_TASK_CANCELLED, result.reason)
        val awaited = asked.await()
        assertEquals(QuestionState.CANCELLED, awaited.state)
        assertTrue(awaited.answer == null)
        assertNull(questions.pending())
    }

    @Test
    @DisplayName("answering with no pending question reports NO_PENDING")
    fun answerWithNoQuestion() {
        val questions = UserQuestions("task-1")

        assertEquals(AnswerStatus.NO_PENDING, questions.answer(null, "Paris").status)
        assertEquals(
            QuestionState.EXPIRED,
            questions.expirePending(UserQuestions.REASON_SERVER_RESTART).state,
        )
    }
}
