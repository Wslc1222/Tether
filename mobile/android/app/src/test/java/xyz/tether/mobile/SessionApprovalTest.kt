package xyz.tether.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionApprovalTest {
    private val options = listOf(
        ApprovalOption("turn", "只在这轮允许", true),
        ApprovalOption("acceptForSession", "保留到会话结束", true),
        ApprovalOption("cancel", "取消执行", false),
        ApprovalOption("accept", "Run once", true),
        ApprovalOption("decline", "拒绝", false),
        ApprovalOption("execpolicy", "永久保存命令规则", true),
        ApprovalOption("network-allow", "允许此域名", true),
        ApprovalOption("network-deny", "禁止此域名", false),
        ApprovalOption("custom:42", "拒绝", true),
        ApprovalOption("other", "", false),
    )
    private val request = PendingApproval("approval", "session", "turn", "执行命令", options = options)

    @Test
    fun swipingNeverSelectsAnAllowOptionAndQuickActionsShareTheRequest() {
        assertNull(swipeDecision(request, 80f))
        val reject = requireNotNull(swipeDecision(request, -80f))
        assertNull(reject.optionId)
        val store = ConversationStore()
        val quick = store.session("mac", request.sessionId)
        quick.question(request.controlKey)?.page = 2
        assertEquals(2, store.session("mac", request.sessionId).question(request.controlKey)?.page)
        assertEquals(0, quick.question(request.copy(requestId = "new").controlKey)?.page)
    }

    @Test
    fun labelsNeverDetermineDecisionsAndNullRejectionIsIndependent() {
        val choices = approvalChoices(request)
        assertEquals(options.map { it.id }, choices.filter { it.optionId != null }.map { it.optionId })
        val received = mutableListOf<String?>()
        for (option in options) {
            val choice = choices.single { it.optionId == option.id }
            assertEquals(option.label.ifBlank { option.id }, choice.label)
            assertEquals(option.allow, choice.allow)
            val state = ConversationState("host", CoroutineScope(Dispatchers.Unconfined))
            state.approve(request, choice) { received += it }
        }
        val reject = choices.single { it.optionId == null }
        assertFalse(reject.allow)
        ConversationState("host", CoroutineScope(Dispatchers.Unconfined)).approve(request, reject) { received += it }
        assertEquals(options.map { it.id } + listOf<String?>(null), received)
        assertNull(approvalChoices(request.copy(options = emptyList())).single().optionId)
    }

    @Test
    fun inlineAndInspectorCannotSubmitTheSameApprovalTwice() = runBlocking {
        val gate = CompletableDeferred<Unit>()
        val state = ConversationState("host", this)
        val submitted = mutableListOf<String?>()
        val choices = approvalChoices(request)
        state.approve(request, choices.single { it.optionId == "cancel" }) {
            submitted += it
            gate.await()
        }
        assertTrue(state.acting)
        state.approve(request, choices.first()) { submitted += it }
        gate.complete(Unit)
        kotlinx.coroutines.yield()
        assertFalse(state.acting)
        state.approve(request, choices.first()) { submitted += it }
        assertEquals(listOf("cancel"), submitted)
    }

    @Test
    fun failedDecisionCanBeRetriedAndNextApprovalIsIndependent() {
        val state = ConversationState("host", CoroutineScope(Dispatchers.Unconfined))
        val reject = approvalChoices(request).single { it.optionId == null }
        state.approve(request, reject) { error("离线") }
        assertEquals("离线", state.failure)
        assertNull(state.submittedApproval)
        val sent = mutableListOf<String?>()
        state.approve(request, reject) { sent += it }
        val next = request.copy(approvalId = "next")
        state.approve(next, approvalChoices(next).single { it.optionId == "turn" }) { sent += it }
        assertEquals(listOf(null, "turn"), sent)
        assertNull(state.failure)
    }

    @Test
    fun questionKeepsAnswersForRetryAndClearsSensitiveTextOnSuccessOrReplacement() {
        val state = ConversationState("host", CoroutineScope(Dispatchers.Unconfined))
        val question = PendingUserQuestion("q", "session", "turn", questions = listOf(
            UserQuestion("first", prompt = "范围"),
            UserQuestion("second", prompt = "密答", secret = true),
        ))
        val progress = requireNotNull(state.question(question.controlKey))
        progress.page = 1
        progress.selections["first"] = listOf("file")
        progress.custom["second"] = "temporary"
        state.answer(question) { error("离线") }
        assertEquals("temporary", state.question(question.controlKey)?.custom?.get("second"))
        var calls = 0
        repeat(2) { state.answer(question) { calls++ } }
        assertEquals(1, calls)
        assertTrue(progress.custom.isEmpty())
        assertTrue(progress.selections.isEmpty())
        assertEquals(0, state.question(question.copy(questionId = "next").controlKey)?.page)
        assertNull(state.question(null))
    }

    @Test
    fun reusedLocalIdsAllowIndependentDecisionsAndAnswersOnTheNextTurn() {
        val state = ConversationState("host", CoroutineScope(Dispatchers.Unconfined))
        val sent = mutableListOf<String>()
        val approval = request.copy(approvalId = "a", requestId = "req-1")
        val question = PendingUserQuestion("q", "session", "req-1", questions = listOf(
            UserQuestion("field", prompt = "范围"), UserQuestion("secret", prompt = "密答", secret = true),
        ))
        for (turn in listOf("req-1", "req-2")) {
            val a = approval.copy(requestId = turn)
            val q = question.copy(requestId = turn)
            val progress = requireNotNull(state.question(q.controlKey))
            assertEquals(0, progress.page)
            assertTrue(progress.custom.isEmpty())
            assertTrue(progress.selections.isEmpty())
            progress.page = 1
            progress.custom["secret"] = turn
            progress.selections["field"] = listOf("file")
            val choice = approvalChoices(a).single { it.optionId == "turn" }
            repeat(2) {
                state.approve(a, choice) { sent += "$turn/$it" }
                state.answer(q) { sent += "$turn/${progress.custom["secret"]}" }
            }
            assertEquals(a.controlKey, state.submittedApproval)
            assertEquals(q.controlKey, state.submittedQuestion)
        }
        assertEquals(listOf("req-1/turn", "req-1/req-1", "req-2/turn", "req-2/req-2"), sent)
    }

    @Test
    fun lateAnswerDoesNotClearProgressForAReusedQuestionId() = runBlocking {
        val state = ConversationState("host", this)
        val old = PendingUserQuestion("q", "s", "req-1", questions = emptyList())
        val next = old.copy(requestId = "req-2")
        val gate = CompletableDeferred<Unit>()
        state.question(old.controlKey)?.custom?.set("field", "old")
        state.answer(old) { gate.await() }
        val progress = requireNotNull(state.question(next.controlKey))
        assertTrue(progress.custom.isEmpty())
        progress.custom["field"] = "new"
        gate.complete(Unit)
        kotlinx.coroutines.yield()
        assertEquals("new", progress.custom["field"])
        assertEquals(old.controlKey, state.submittedQuestion)
    }
}
