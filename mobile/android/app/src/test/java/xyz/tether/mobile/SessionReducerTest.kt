package xyz.tether.mobile

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.encodeToJsonElement
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionReducerTest {
    private val first = Session("s1", "首个会话", "w1", "codex")
    private val second = Session("s2", "第二个会话", "w2", "agy")
    private val host = HostInfo("mac-dev", "Mac Studio")

    @Test
    fun snapshotAndReplayApplyInSequenceAndCountDistinctPendingSessions() {
        val approval = PendingApproval("a1", first.id, "r1", "审批")
        val question = PendingUserQuestion("q1", first.id, "r1", questions = emptyList())
        val otherQuestion = question.copy(questionId = "q2", sessionId = second.id)
        val initial = SessionReducer.authenticate(
            SessionState(),
            AppFrame.Ok(host, 12, Snapshot(sessions = listOf(first, second), pendingApprovals = listOf(approval))),
            sinceSeq = 0,
        )
        assertEquals(1, initial.pendingCount)
        val addFirst = frame(13, "core.question_updated", QuestionUpdated(first.id, question))
        val addSecond = frame(14, "core.question_updated", QuestionUpdated(second.id, otherQuestion))
        val clearFirst = frame(15, "core.question_updated", QuestionUpdated(first.id))
        val resumed = SessionReducer.authenticate(
            initial,
            AppFrame.Ok(host, 15, Snapshot(), listOf(addSecond, clearFirst, addFirst, addSecond)),
            sinceSeq = 12,
        )
        assertEquals(15L, resumed.latestSeq)
        assertEquals(setOf("s1", "s2"), resumed.pendingSessionIds)
        assertEquals(2, resumed.pendingCount)
        assertNull(resumed.questions[first.id])
        assertSame(resumed, SessionReducer.apply(resumed, addFirst))
        assertEquals(1, SessionReducer.apply(resumed, frame(16, "core.approval_updated", ApprovalUpdated(first.id))).pendingCount)
    }

    @Test
    fun fallingOutsideReplayRingRebuildsSnapshotAndDiscardsRemovedTimeline() {
        val old = SessionReducer.replaceSnapshot(
            SessionState(timeline = TimelineWindow(first.id)),
            Snapshot(sessions = listOf(first)),
            latestSeq = 14,
        )
        val snapshot = Snapshot(sessions = listOf(second), permissionMode = PermissionMode.AutoExecute)
        val result = SessionReducer.authenticate(
            old,
            AppFrame.Ok(
                host,
                50,
                snapshot,
                listOf(frame(50, "core.session_updated", SessionUpdated(first))),
            ),
            sinceSeq = 14,
        )
        assertEquals(setOf(second.id), result.sessions.keys)
        assertEquals(50L, result.latestSeq)
        assertEquals(PermissionMode.AutoExecute, result.permissionMode)
        assertNull(result.timeline)
    }

    @Test
    fun timelineKeepsLoadedEventsAndDeduplicatesLiveHistoryOverlap() {
        val prior = List(TIMELINE_WINDOW_SIZE) { entry(it) }
        val latest = prior.indices.fold(SessionState(timeline = TimelineWindow(first.id))) { state, i ->
            SessionReducer.apply(state, frame(i + 1L, "core.session_event", SessionEventAppended(prior[i])))
        }
        val duplicate = frame(TIMELINE_WINDOW_SIZE + 1L, "core.session_event", SessionEventAppended(prior.last()))
        val ignoredSession = frame(TIMELINE_WINDOW_SIZE + 2L, "core.session_event", SessionEventAppended(entry(1000).copy(sessionId = second.id)))
        val newestEntry = entry(TIMELINE_WINDOW_SIZE)
        val append = frame(TIMELINE_WINDOW_SIZE + 3L, "core.session_event", SessionEventAppended(newestEntry))
        val reduced = listOf(duplicate, ignoredSession, append).fold(latest, SessionReducer::apply)
        val window = requireNotNull(reduced.timeline)
        assertEquals(prior + newestEntry, window.events)
        assertFalse(window.hasOlder)
        assertFalse(window.hasNewer)
        assertEquals(window, SessionReducer.mergeNewestTimeline(window, TimelineWindow(first.id, prior)))
    }

    @Test
    fun legacyTimelineSlicesExclusiveCursorAndMergedPagesStillAcceptLiveEvents() {
        val entries = List(5) { entry(it) }
        val wire = JsonArray(entries.map { WireJson.encodeToJsonElement(it) })
        val newest = decodeTimelineWindow(wire, first.id, size = 2)
        assertEquals(entries.takeLast(2), newest.events)
        assertTrue(newest.hasOlder)
        assertFalse(newest.hasNewer)
        val older = decodeTimelineWindow(wire, first.id, beforeId = newest.events.first().id, size = 2)
        assertEquals(entries.subList(1, 3), older.events)
        val firstPage = decodeTimelineWindow(wire, first.id, beforeId = older.events.first().id, size = 2)
        assertEquals(entries.take(1), firstPage.events)
        assertTrue(firstPage.hasNewer)
        assertFalse(firstPage.hasOlder)
        val merged = SessionReducer.prependTimeline(SessionReducer.prependTimeline(newest, older), firstPage)
        val result = SessionReducer.apply(
            SessionState(timeline = merged),
            frame(1, "core.session_event", SessionEventAppended(entry(5))),
        )
        assertEquals(TimelineWindow(first.id, entries + entry(5)), result.timeline)
    }

    @Test
    fun serverTimelinePageTrustsFlagsAndDoesNotSearchForCursorInResponse() {
        val events = listOf(entry(3), entry(4))
        val response = JsonObject(mapOf(
            "events" to JsonArray(events.map { WireJson.encodeToJsonElement(it) }),
            "has_older" to JsonPrimitive(true),
            "has_newer" to JsonPrimitive(true),
        ))
        val older = decodeTimelineWindow(response, first.id, beforeId = entry(5).id)
        assertEquals(TimelineWindow(first.id, events, hasOlder = true, hasNewer = true), older)
        val newest = TimelineWindow(first.id, listOf(entry(4), entry(5)), hasOlder = true)
        assertEquals(
            TimelineWindow(first.id, listOf(entry(3), entry(4), entry(5)), hasOlder = true),
            SessionReducer.prependTimeline(newest, older),
        )
    }

    @Test
    fun workspacePagesAppendDistinctSummariesAndRetainFresherLiveRevisions() {
        val live = first.copy(title = "新标题", updatedAtMs = 40)
        val inline = SessionUsage(context = ContextUsage(24, 50), updatedAtMs = 30)
        val snapshot = Snapshot(sessions = listOf(live, second), sessionTotal = 22, workspaceSessionTotals = mapOf("w1" to 21))
        val initial = SessionReducer.replaceSnapshot(SessionState(), snapshot, 10)
        val key = SessionPageKey("w1", "all")
        val entry = Session("extra", "旧会话", "w1", "codex", usage = inline)
        val firstPage = SessionReducer.mergeSessionPage(initial, SessionPage(listOf(first), 21, 0, 1, true), key)
        val next = SessionReducer.mergeSessionPage(firstPage, SessionPage(listOf(first, entry), 21, 1, 3, true), key)
        assertEquals(setOf("s1", "s2", "extra"), next.sessions.keys)
        assertEquals(live, next.sessions[first.id])
        assertEquals(inline, next.usages[entry.id])
        assertEquals(LoadedSessions(listOf(first.id, entry.id), 21, 3, true), next.workspacePages[key])
        assertEquals(21, next.workspaceTotal("w1"))
        assertEquals(22, next.totalSessions)
    }

    @Test
    fun compactActivityExpandsUnloadedWorkspacesAndOldSnapshotsDeriveActivityLocally() {
        val historical = first.copy(workspaceId = "cold", title = "已归档", updatedAtMs = 100)
        val running = second.copy(status = SessionStatus.Running)
        val approval = PendingApproval("a1", second.id, "r1", "审批")
        val compact = Snapshot(
            sessions = listOf(running),
            sessionTotal = 28,
            workspaceSessionTotals = mapOf("cold" to 18),
            workspaceActivity = mapOf("cold" to WorkspaceActivity(), "busy" to WorkspaceActivity(pending = 2)),
        )
        val state = SessionReducer.replaceSnapshot(SessionState(), compact, 1)
        assertFalse(state.defaultWorkspaceExpanded("cold", null))
        assertTrue(state.defaultWorkspaceExpanded("cold", "cold"))
        assertTrue(state.defaultWorkspaceExpanded("busy", null))
        assertTrue(state.defaultWorkspaceExpanded("w2", null))
        assertEquals(18, state.workspaceTotal("cold"))
        val legacy = SessionReducer.replaceSnapshot(
            SessionState(), Snapshot(sessions = listOf(historical, running), pendingApprovals = listOf(approval)), 1,
        )
        assertEquals(2, legacy.totalSessions)
        assertEquals(WorkspaceActivity(1, 1), legacy.activity("w2"))
        assertEquals(listOf(running), legacy.localSessionPage(null, SessionFilter.Pending, null, 0, 10).sessions)
        assertEquals(listOf(running), legacy.localSessionPage(null, SessionFilter.Running, null, 0, 10).sessions)
        assertEquals(listOf(historical), legacy.localSessionPage(null, SessionFilter.All, "归档", 0, 10).sessions)
        assertEquals(listOf(running), legacy.localSessionPage(null, SessionFilter.All, null, 0, 1).sessions)
    }

    @Test
    fun compactActivityCountsPendingSessionsOnceAcrossApprovalAndQuestionEvents() {
        val approval = PendingApproval("a1", first.id, "r1", "审批")
        val question = PendingUserQuestion("q1", first.id, "r1", questions = emptyList())
        val initial = SessionReducer.replaceSnapshot(
            SessionState(), Snapshot(sessions = listOf(first), workspaceActivity = mapOf("w1" to WorkspaceActivity())), 1,
        )
        val events = listOf(
            frame(2, "core.approval_updated", ApprovalUpdated(first.id, approval)),
            frame(3, "core.question_updated", QuestionUpdated(first.id, question)),
            frame(4, "core.approval_updated", ApprovalUpdated(first.id)),
        )
        val updated = events.fold(initial, SessionReducer::apply)
        assertEquals(1, updated.activity("w1").pending)
        val cleared = SessionReducer.apply(updated, frame(5, "core.question_updated", QuestionUpdated(first.id)))
        assertFalse(cleared.defaultWorkspaceExpanded("w1", null))
    }

    @Test
    fun timelineGroupsThoughtAndToolStepsUntilReplyOrTurnChanges() {
        val events = listOf(
            entry(1).copy(kind = SessionEventKind.ThoughtDelta("检查")),
            entry(2).copy(kind = SessionEventKind.ThoughtDelta("状态")),
            entry(3).copy(kind = SessionEventKind.ToolCall("exec", "git status", true)),
            entry(4).copy(kind = SessionEventKind.ToolCall("read", "Endpoint.kt", true)),
            entry(5).copy(kind = SessionEventKind.ThoughtDelta("检查测试")),
            entry(6).copy(requestId = "r2", kind = SessionEventKind.ToolCall("exec", "gradlew", false)),
            entry(7).copy(requestId = "r2", kind = SessionEventKind.AssistantDelta("已完成")),
            entry(8).copy(requestId = "r2", kind = SessionEventKind.Completed("已完成")),
        )
        val entries = aggregateTimeline(events)
        assertEquals(listOf("event-1", "event-6", "event-7", "event-8"), entries.map { it.event.id })
        assertEquals(listOf("event-1", "event-3", "event-4", "event-5"), entries[0].steps.map { it.event.id })
        assertEquals("检查状态", entries[0].steps.first().mergedText)
        assertEquals(1, entries[1].steps.size)
        assertEquals("已完成", entries[2].mergedText)
        assertNull(entries[3].mergedText)
    }

    @Test
    fun removingWorkspaceAlsoRemovesItsSessionAndPendingControls() {
        val initial = SessionReducer.replaceSnapshot(
            SessionState(timeline = TimelineWindow(first.id)),
            Snapshot(
                workspaces = listOf(Workspace("w1", "首个工作区", "/one"), Workspace("w2", "第二个工作区", "/two")),
                sessions = listOf(first, second),
                pendingApprovals = listOf(PendingApproval("a1", first.id, "r1", "审批")),
                usages = mapOf(first.id to SessionUsage()),
            ),
            latestSeq = 14,
        )
        val resolved = SessionReducer.apply(
            initial,
            frame(15, "core.workspace_changed", WorkspaceChanged(listOf(initial.workspaces.last()))),
        )
        assertEquals(setOf(second.id), resolved.sessions.keys)
        assertEquals(0, resolved.pendingCount)
        assertTrue(resolved.usages.isEmpty())
        assertNull(resolved.timeline)
    }

    private fun entry(index: Int) = SessionEvent(
        "event-$index",
        first.id,
        "r1",
        index.toLong(),
        SessionEventKind.AssistantDelta("正文 $index"),
    )

    private inline fun <reified T> frame(seq: Long, name: String, payload: T): AppFrame.Event =
        AppFrame.Event(seq, name, WireJson.encodeToJsonElement(payload) as JsonObject)
}
