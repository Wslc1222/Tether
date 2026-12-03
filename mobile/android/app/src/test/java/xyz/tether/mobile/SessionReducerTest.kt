package xyz.tether.mobile

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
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
    fun timelineRetainsOnlyNewestWindowAndDeduplicatesLiveHistoryOverlap() {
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
        assertEquals(prior.drop(1) + newestEntry, window.events)
        assertTrue(window.hasOlder)
        assertFalse(window.hasNewer)
        assertEquals(window, SessionReducer.mergeNewestTimeline(window, TimelineWindow(first.id, prior)))
    }

    @Test
    fun olderTimelineUsesExclusiveCursorWithoutRetainingNewestEntries() {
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
        val result = SessionReducer.apply(
            SessionState(timeline = firstPage),
            frame(1, "core.session_event", SessionEventAppended(entry(5))),
        )
        assertSame(firstPage, result.timeline)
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
