package xyz.tether.mobile

import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SessionNotificationsTest {
    @Test
    fun approvalAndQuestionOnlyNotifyWhenStillPending() {
        val approval = frame("core.approval_updated", """{
            "session_id":"s1","approval":{"approval_id":"a1","session_id":"s1","request_id":"r1","title":"确认"}
        }""")
        val question = frame("core.question_updated", """{
            "session_id":"s1","question":{"question_id":"q1","session_id":"s1","request_id":"r1","questions":[]}
        }""", seq = 2)
        val pending = SessionReducer.apply(SessionReducer.apply(SessionState(), approval), question)
        assertEquals(SessionNotice("s1", NoticeKind.Approval), approval.sessionNotice(pending))
        assertEquals(SessionNotice("s1", NoticeKind.Question), question.sessionNotice(pending))

        val clearedApproval = frame("core.approval_updated", """{"session_id":"s1","approval":null}""", seq = 3)
        val clearedQuestion = frame("core.question_updated", """{"session_id":"s1","question":null}""", seq = 4)
        val recovered = SessionReducer.apply(SessionReducer.apply(pending, clearedApproval), clearedQuestion)
        assertNull(clearedApproval.sessionNotice(recovered))
        assertNull(clearedQuestion.sessionNotice(recovered))
        assertNull(approval.sessionNotice(recovered))
        assertNull(question.sessionNotice(recovered))
    }

    @Test
    fun terminalEventsRetainTheSessionDestination() {
        val cases = mapOf(
            """{"type":"completed","summary":"完成"}""" to NoticeKind.Completed,
            """{"type":"failed","message":"失败"}""" to NoticeKind.Failed,
            """{"type":"cancelled"}""" to NoticeKind.Cancelled,
        )
        for ((kind, expected) in cases) {
            assertEquals(
                SessionNotice("s1", expected),
                frame("core.session_event", """{"event":{"id":"e1","session_id":"s1","timestamp_ms":1,"kind":$kind}}""")
                    .sessionNotice(SessionState()),
            )
        }
    }

    @Test
    fun streamingDeltasDoNotNotify() {
        val delta = frame("core.session_event", """{
            "event":{"id":"e1","session_id":"s1","timestamp_ms":1,"kind":{"type":"assistant_delta","text":"继续"}}
        }""")
        assertNull(delta.sessionNotice(SessionState()))
    }

    private fun frame(name: String, data: String, seq: Long = 1) =
        AppFrame.Event(seq, name, WireJson.parseToJsonElement(data).jsonObject)
}
