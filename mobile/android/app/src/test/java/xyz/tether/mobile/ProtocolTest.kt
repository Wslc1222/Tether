package xyz.tether.mobile

import kotlinx.serialization.decodeFromString
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ProtocolTest {
    @Test
    fun helloExplicitlyRequestsCompactAndProbeUsesDedicatedFrames() {
        val hello = WireJson.encodeToString<AppFrame>(AppFrame.Hello("phone", "token", 7))
        val fields = WireJson.parseToJsonElement(hello).jsonObject
        assertEquals("compact", fields.getValue("snapshot_mode").jsonPrimitive.content)
        assertEquals("7", fields.getValue("since_seq").jsonPrimitive.content)
        val probe = WireJson.encodeToString<AppFrame>(AppFrame.Probe("phone", "token"))
        assertEquals(
            WireJson.parseToJsonElement("""{"type":"auth.probe","device_id":"phone","device_token":"token"}"""),
            WireJson.parseToJsonElement(probe),
        )
        val info = WireJson.decodeFromString<AppFrame>(
            """{"type":"auth.probe_ok","host_info":{"host_id":"mac-dev","host_name":"Mac"},"runner_ids":["codex"],"pending_count":2,"running_count":4,"session_total":30}""",
        ) as AppFrame.ProbeOk
        assertEquals(AppFrame.ProbeOk(HostInfo("mac-dev", "Mac"), listOf("codex"), 2, 4, 30), info)
    }

    @Test
    fun compactSnapshotAndPageDecodeTotalsActivityAndInlineUsage() {
        val snapshot = WireJson.decodeFromString<Snapshot>(
            """{"session_total":30,"workspace_session_totals":{"w1":20},"workspace_activity":{"w1":{"pending":2,"latest_updated_at_ms":90},"w2":{"running":3}}}""",
        )
        assertTrue(snapshot.sessions.isEmpty())
        assertEquals(30, snapshot.sessionTotal)
        assertEquals(20, snapshot.workspaceSessionTotals["w1"])
        assertEquals(WorkspaceActivity(pending = 2, latestUpdatedAtMs = 90), snapshot.workspaceActivity["w1"])
        assertEquals(WorkspaceActivity(running = 3), snapshot.workspaceActivity["w2"])
        val page = WireJson.decodeFromString<SessionPage>(
            """{"sessions":[{"id":"s1","title":"修复","workspace_id":"w1","runner_id":"codex","usage":{"context":{"used_tokens":2000,"window_tokens":10000}}}],"total":20,"offset":10,"next_offset":11,"has_more":true}""",
        )
        assertEquals(ContextUsage(2000, 10000), page.sessions.single().usage?.context)
        assertEquals(SessionPage(page.sessions, 20, 10, 11, true), page)
    }

    @Test
    fun authOkDecodesSnapshotAndReencodesMissedEventEnvelope() {
        val frame = WireJson.decodeFromString<RelayFrame>(
            """
            {
              "type":"relay.forward",
              "payload":{
                "type":"auth.ok",
                "host_info":{"host_id":"mac-xxxx","host_name":"Mac Studio","os_version":"macOS 15","tether_version":"0.1.0","transport":"自建中继"},
                "latest_seq":12,
                "snapshot":{
                  "permission_mode":"read_only",
                  "sessions":[{"id":"s1","title":"修复","workspace_id":"w1","runner_id":"codex","origin":{"type":"brain","brain_id":"dot"},"status":"running"}],
                  "pending_approvals":{"s1":{"approval_id":"a1","session_id":"s1","request_id":"r1","title":"允许执行？"}},
                  "pending_questions":[]
                },
                "missed_events":[{"type":"event","seq":12,"event":"core.queue_updated","data":{"session_id":"s1","queued":[]}}]
              }
            }
            """.trimIndent(),
        ) as RelayFrame.Forward
        val auth = frame.payload as AppFrame.Ok
        assertEquals("mac-xxxx", auth.hostInfo.hostId)
        assertEquals(12L, auth.latestSeq)
        assertEquals(PermissionMode.ReadOnly, auth.snapshot.permissionMode)
        assertEquals("dot", auth.snapshot.sessions.single().origin.brainId)
        assertEquals("a1", auth.snapshot.pendingApprovals.single().approvalId)
        assertNull(auth.snapshot.sessionTotal)
        assertTrue(auth.snapshot.workspaceSessionTotals.isEmpty())
        assertTrue(auth.snapshot.workspaceActivity.isEmpty())
        val encoded = WireJson.encodeToString<RelayFrame>(frame)
        assertTrue(encoded.contains(""""missed_events":[{"type":"event""""))
        assertEquals(frame, WireJson.decodeFromString<RelayFrame>(encoded))
    }

    @Test
    fun rpcSuccessAndFailureRoundTrip() {
        val success = WireJson.decodeFromString<AppFrame>(
            """{"type":"rpc.res","id":"req-1","ok":true,"result":{"request_id":"r1"}}""",
        ) as AppFrame.RpcResponse
        assertTrue(success.ok)
        assertEquals("r1", success.result?.jsonObject?.get("request_id")?.jsonPrimitive?.content)
        assertNull(success.error)
        val failure = WireJson.decodeFromString<AppFrame>(
            """{"type":"rpc.res","id":"req-2","ok":false,"error":{"code":"not_found","message":"未找到审批请求"}}""",
        ) as AppFrame.RpcResponse
        assertFalse(failure.ok)
        assertEquals("not_found", failure.error?.code)
        assertNull(failure.result)
        listOf(success, failure).forEach { response ->
            assertEquals(response, WireJson.decodeFromString<AppFrame>(WireJson.encodeToString<AppFrame>(response)))
        }
    }

    @Test
    fun approvalEventsPreserveOptionIdsAndNullResolutions() {
        val added = event(
            """
            {"type":"event","seq":59,"event":"core.approval_updated","data":{
              "session_id":"s1","approval":{"approval_id":"a1","session_id":"s1","request_id":"r1","title":"允许执行？",
              "detail":"pwd","options":[{"id":"acceptForSession","label":"本会话始终允许","allow":true}]}
            }}
            """,
        ).decodeData<ApprovalUpdated>()
        assertEquals("s1", added.sessionId)
        assertEquals("pwd", added.approval?.detail)
        assertEquals("acceptForSession", added.approval?.options?.single()?.id)
        val cleared = event(
            """{"type":"event","seq":60,"event":"core.approval_updated","data":{"session_id":"s1","approval":null}}""",
        ).decodeData<ApprovalUpdated>()
        assertNull(cleared.approval)
    }

    @Test
    fun questionEventsDecodeAnswerOptionsAndNullResolutions() {
        val added = event(
            """
            {"type":"event","seq":61,"event":"core.question_updated","data":{
              "session_id":"s1","question":{"question_id":"q1","session_id":"s1","request_id":"r1","questions":[
                {"id":"first","prompt":"选择目标","multi_select":true,"allow_custom":true,"options":[{"value":"work","label":"工作"}]},
                {"id":"secret","prompt":"输入密钥","secret":true,"allow_custom":true}
              ]}
            }}
            """,
        ).decodeData<QuestionUpdated>()
        assertEquals("q1", added.question?.questionId)
        val questions = requireNotNull(added.question).questions
        assertTrue(questions.first().multiSelect)
        assertTrue(questions.first().allowCustom)
        assertEquals("work", questions.first().options.single().value)
        assertTrue(questions.last().secret)
        val cleared = event(
            """{"type":"event","seq":62,"event":"core.question_updated","data":{"session_id":"s1","question":null}}""",
        ).decodeData<QuestionUpdated>()
        assertNull(cleared.question)
    }

    @Test
    fun sessionEventsDecodeNestedKindAndAttachments() {
        val appended = event(
            """
            {"type":"event","seq":63,"event":"core.session_event","data":{"event":{
              "id":"e1","session_id":"s1","request_id":"r1","timestamp_ms":1733000000018,
              "kind":{"type":"prompt","sender":"Dot","text":"检查截图","images":[{"path":"/tmp/shot.jpg","mime_type":"image/jpeg","name":"shot.jpg"}]}
            }}}
            """,
        ).decodeData<SessionEventAppended>().event
        assertEquals("s1", appended.sessionId)
        assertEquals(1733000000018L, appended.timestampMs)
        val prompt = appended.kind as SessionEventKind.Prompt
        assertEquals("Dot", prompt.sender)
        assertEquals("/tmp/shot.jpg", prompt.images.single().path)
        assertEquals("image/jpeg", prompt.images.single().mimeType)
    }

    private fun event(source: String): AppFrame.Event {
        val decoded = WireJson.decodeFromString<AppFrame>(source) as AppFrame.Event
        val encoded = WireJson.encodeToString<AppFrame>(decoded)
        assertEquals(WireJson.parseToJsonElement(source), WireJson.parseToJsonElement(encoded))
        return decoded
    }
}
