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
    @Test fun recentEventsStayBoundedThroughReplayDeletionAndLocalDismissal() {
        fun completed(seq: Long, id: Long) = frame(seq, "core.session_event", SessionEventAppended(
            SessionEvent("e$id", if (id == 21L) first.id else second.id, timestampMs = id,
                kind = SessionEventKind.Completed("完成", listOf("file")))))
        var state = SessionReducer.replaceSnapshot(SessionState(), Snapshot(sessions = listOf(first, second)), 0, stream)
        for (i in 1L..21L) state = SessionReducer.apply(state, completed(i, i))
        assertEquals(20, state.recentCompletions.size)
        assertEquals("e2", state.recentCompletions.last().eventId)
        assertEquals(1, state.recentCompletions.first().changedFilesCount)
        val replay = SessionReducer.authenticate(state,
            AppFrame.Ok(host, 22, Snapshot(), listOf(completed(22, 20)), streamId = stream), 21)
        assertEquals(state.recentCompletions, replay.recentCompletions)
        val remaining = SessionReducer.apply(replay, frame(23, "core.session_deleted", SessionDeleted(first.id)))
        assertEquals(19, remaining.recentCompletions.size)
        assertTrue(remaining.clearCompletions().recentCompletions.isEmpty())
        assertTrue(second.id in remaining.clearCompletions().sessions)
        assertTrue(SessionReducer.replaceSnapshot(state, Snapshot(), 24).recentCompletions.isEmpty())
    }

    private val first = Session("s1", "首个会话", "w1", "codex")
    private val second = Session("s2", "第二个会话", "w2", "agy")
    private val host = HostInfo("mac-dev", "Mac Studio")
    private val stream = "bridge-a"

    @Test
    fun permissionEventsUpdateTheGlobalModeAndAdvanceTheCursor() {
        val frame = WireJson.decodeFromString<AppFrame>(
            """{"type":"event","seq":1,"event":"core.permission_mode_updated","data":{"mode":"full_access"}}""",
        ) as AppFrame.Event
        val updated = SessionReducer.apply(SessionState(), frame)
        assertEquals(PermissionMode.FullAccess, updated.permissionMode)
        assertEquals(1L, updated.latestSeq)

        val future = frame.copy(seq = 2, data = JsonObject(mapOf("mode" to JsonPrimitive("future_mode"))))
        assertEquals(PermissionMode.CliDefault, SessionReducer.apply(updated, future).permissionMode)
    }

    @Test
    fun snapshotAndReplayApplyInSequenceAndCountDistinctPendingSessions() {
        val approval = PendingApproval("a1", first.id, "r1", "审批")
        val question = PendingUserQuestion("q1", first.id, "r1", questions = emptyList())
        val otherQuestion = question.copy(questionId = "q2", sessionId = second.id)
        val initial = SessionReducer.authenticate(
            SessionState(),
            AppFrame.Ok(host, 12, Snapshot(sessions = listOf(first, second), pendingApprovals = listOf(approval)), streamId = stream),
            sinceSeq = 0,
        )
        assertEquals(1, initial.pendingCount)
        val addFirst = frame(13, "core.question_updated", QuestionUpdated(first.id, question))
        val addSecond = frame(14, "core.question_updated", QuestionUpdated(second.id, otherQuestion))
        val clearFirst = frame(15, "core.question_updated", QuestionUpdated(first.id))
        val resumed = SessionReducer.authenticate(
            initial,
            AppFrame.Ok(host, 15, Snapshot(), listOf(addFirst, addSecond, clearFirst), streamId = stream),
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
    fun fallingOutsideReplayRingInvalidatesTimelineEvenWhenSessionRemainsInSnapshot() {
        val firstPage = TimelineWindow(first.id, listOf(entry(1)))
        val old = SessionReducer.replaceSnapshot(SessionState(), Snapshot(sessions = listOf(first)), latestSeq = 14, streamId = stream)
            .copy(timeline = firstPage)
        val snapshot = Snapshot(sessions = listOf(first, second), permissionMode = PermissionMode.AutoExecute)
        val result = SessionReducer.authenticate(
            old,
            AppFrame.Ok(
                host,
                2200,
                snapshot,
                listOf(frame(2200, "core.session_updated", SessionUpdated(first))),
                streamId = stream,
            ),
            sinceSeq = 14,
        )
        assertEquals(setOf(first.id, second.id), result.sessions.keys)
        assertEquals(2200L, result.latestSeq)
        assertEquals(old.snapshotGeneration + 1, result.snapshotGeneration)
        assertEquals(PermissionMode.AutoExecute, result.permissionMode)
        assertNull(result.timeline)
        assertTrue(result.needsTimeline(first.id))
    }

    @Test
    fun contiguousReplayRetainsWorkspaceWindowsAndReplaysEventsIntoOpenTimeline() {
        val a = SessionPageKey("w1", SessionFilter.All)
        val b = SessionPageKey("w2", SessionFilter.All)
        val search = SessionPageKey(null, SessionFilter.Pending, "会话")
        val snapshot = Snapshot(sessions = listOf(first, second), listRevision = 8, sessionTotal = 40)
        val windows = mapOf(a to LoadedSessions(listOf(first.id), 28, 15, true, 8), b to LoadedSessions(listOf(second.id), 12, 10, true, 8))
        val initial = SessionReducer.replaceSnapshot(SessionState(), snapshot, 1, stream)
            .copy(timeline = TimelineWindow(first.id, listOf(entry(1))), workspacePages = windows, searchPages = mapOf(search to windows.getValue(a)))
        val changed = first.copy(status = SessionStatus.Running)
        val resumed = SessionReducer.authenticate(initial, AppFrame.Ok(host, 4, snapshot.copy(sessions = listOf(changed, second), listRevision = 9), listOf(
            frame(2, "core.session_event", SessionEventAppended(entry(2))),
            frame(3, "core.session_updated", SessionUpdated(changed)),
            frame(4, "mobile.summary_updated", MobileSummaryUpdated(40, 9, emptyMap(), emptyMap())),
        ), streamId = stream), sinceSeq = 1)
        assertEquals(initial.snapshotGeneration, resumed.snapshotGeneration)
        assertEquals(listOf(entry(1), entry(2)), resumed.timeline?.events)
        assertFalse(resumed.needsTimeline(first.id))
        assertEquals(windows, resumed.workspacePages)
        assertSame(initial.searchPages, resumed.searchPages)
        assertEquals(9L, resumed.listRevision)
    }

    @Test
    fun reconnectRetriesAnInterruptedInitialTimelineFetchEvenAfterReceivingLiveEvents() {
        val snapshot = Snapshot(sessions = listOf(first))
        val initial = SessionReducer.replaceSnapshot(SessionState(), snapshot, 10, stream)
            .copy(timeline = TimelineWindow(first.id, historyLoaded = false))
        val resumed = SessionReducer.authenticate(initial, AppFrame.Ok(host, 11, snapshot, listOf(
            frame(11, "core.session_event", SessionEventAppended(entry(2))),
        ), streamId = stream), sinceSeq = 10)
        assertEquals(initial.snapshotGeneration, resumed.snapshotGeneration)
        assertEquals(listOf(entry(2)), resumed.timeline?.events)
        assertTrue(resumed.needsTimeline(first.id))
        val fetched = SessionReducer.mergeNewestTimeline(resumed.timeline, TimelineWindow(first.id, listOf(entry(1), entry(2))))
        assertFalse(resumed.copy(timeline = fetched).needsTimeline(first.id))
    }

    @Test
    fun zeroSequenceReconnectOnSameStreamPreservesLoadedPagesSessionsAndTimeline() {
        val workspaceKey = SessionPageKey("w1", SessionFilter.All)
        val searchKey = SessionPageKey(null, SessionFilter.All, "第一")
        val snapshot = Snapshot(sessions = listOf(first), listRevision = 1, sessionTotal = 20)
        val authenticated = SessionReducer.authenticate(SessionState(), AppFrame.Ok(host, 0, snapshot, streamId = stream), 0)
        val cached = SessionReducer.mergeSessionPage(authenticated, SessionPage(listOf(second), 2, 0, 1, true, 1), workspaceKey)
        val opened = SessionReducer.mergeSessionPage(cached, SessionPage(listOf(first), 1, 0, 1, false, 1), searchKey)
            .copy(timeline = TimelineWindow(first.id, listOf(entry(1))))
        val resumed = SessionReducer.authenticate(opened, AppFrame.Ok(host, 0, snapshot.copy(
            permissionMode = PermissionMode.ReadOnly,
            sessionTotal = 21,
            listRevision = 2,
            workspaceSessionTotals = mapOf("w1" to 21),
            workspaceActivity = mapOf("w1" to WorkspaceActivity(running = 1)),
        ), streamId = stream), 0)

        assertEquals(opened.snapshotGeneration, resumed.snapshotGeneration)
        assertEquals(stream, resumed.streamId)
        assertSame(opened.sessions, resumed.sessions)
        assertSame(opened.timeline, resumed.timeline)
        assertSame(opened.workspacePages, resumed.workspacePages)
        assertSame(opened.searchPages, resumed.searchPages)
        assertEquals(PermissionMode.ReadOnly, resumed.permissionMode)
        assertEquals(21, resumed.workspaceTotal("w1"))
        assertEquals(WorkspaceActivity(running = 1), resumed.activity("w1"))
        assertEquals(2L, resumed.listRevision)
    }

    @Test
    fun changedOrMissingStreamReplacesSameSequenceAndRevision() {
        val workspaceKey = SessionPageKey("w1", SessionFilter.All)
        val searchKey = SessionPageKey(null, SessionFilter.All, "会话")
        val snapshot = Snapshot(sessions = listOf(first), listRevision = 8, sessionTotal = 20)
        val loaded = LoadedSessions(listOf(second.id), 20, 1, true, 8)
        val opened = SessionReducer.replaceSnapshot(SessionState(), snapshot, 10, stream).copy(
            sessions = mapOf(first.id to first, second.id to second),
            timeline = TimelineWindow(first.id, listOf(entry(1))),
            workspacePages = mapOf(workspaceKey to loaded),
            searchPages = mapOf(searchKey to loaded),
        )
        for (newStream in listOf("bridge-b", null)) {
            val current = if (newStream == null) opened.copy(streamId = null) else opened
            val replaced = SessionReducer.authenticate(current, AppFrame.Ok(host, 10, snapshot, streamId = newStream), 10)
            assertEquals(newStream, replaced.streamId)
            assertEquals(10L, replaced.latestSeq)
            assertEquals(8L, replaced.listRevision)
            assertEquals(opened.snapshotGeneration + 1, replaced.snapshotGeneration)
            assertEquals(mapOf(first.id to first), replaced.sessions)
            assertNull(replaced.timeline)
            assertTrue(replaced.workspacePages.isEmpty())
            assertTrue(replaced.searchPages.isEmpty())
        }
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
        val key = SessionPageKey("w1", SessionFilter.All)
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
    fun authoritativeSummaryReplacesUnloadedCountsAndCorrectsLatestTimestampAfterDeletion() {
        val w1 = Workspace("w1", "第一个工作区", "/one")
        val w2 = Workspace("w2", "第二个工作区", "/two")
        val cached = first.copy(updatedAtMs = 15)
        val before = SessionReducer.replaceSnapshot(SessionState(), Snapshot(
            workspaces = listOf(w1, w2), sessions = listOf(cached, second), sessionTotal = 12, listRevision = 5,
            workspaceSessionTotals = mapOf("w1" to 10, "w2" to 2),
            workspaceActivity = mapOf("w1" to WorkspaceActivity(running = 1, latestUpdatedAtMs = 99)),
        ), 10)
        val changed = SessionReducer.apply(before, frame(11, "core.session_deleted", SessionDeleted("unloaded")))
        assertEquals(12, changed.totalSessions)
        val removed = SessionReducer.apply(changed, frame(12, "core.workspace_changed", WorkspaceChanged(listOf(w1))))
        val sameTimestamp = SessionReducer.apply(removed, frame(13, "core.session_updated", SessionUpdated(cached.copy(status = SessionStatus.Running))))
        val summary = MobileSummaryUpdated(9, 8, mapOf("w1" to 9), mapOf("w1" to WorkspaceActivity(running = 2, latestUpdatedAtMs = 15)))
        val updated = SessionReducer.apply(sameTimestamp, frame(14, "mobile.summary_updated", summary))
        assertEquals(9, updated.totalSessions)
        assertEquals(9, updated.workspaceTotal("w1"))
        assertEquals(0, updated.workspaceTotal("w2"))
        assertEquals(WorkspaceActivity(running = 2, latestUpdatedAtMs = 15), updated.activity("w1"))
        assertEquals(8L, updated.listRevision)
        val key = SessionPageKey("w1", SessionFilter.All)
        val page = SessionPage(listOf(cached), 10, 0, 1, true, revision = 7)
        assertSame(updated, SessionReducer.mergeSessionPage(updated, page, key))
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
