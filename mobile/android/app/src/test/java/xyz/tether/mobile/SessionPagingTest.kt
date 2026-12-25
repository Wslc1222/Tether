package xyz.tether.mobile

import java.io.IOException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.yield
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionPagingTest {
    private val workspace = SessionPageKey("w1", SessionFilter.All)
    private val search = SessionPageKey(null, SessionFilter.All, "滚动")
    private val sessions = (1..85).map { index -> Session("s$index", "会话 $index", "w1", "codex", updatedAtMs = index.toLong()) }
    private val inserted = Session("new", "顶部新增", "w1", "codex", updatedAtMs = 100)

    @Test
    fun globalDrawerSearchPreservesCompletionsAndReturnsSessionPermissions() {
        val event = RecentCompletion("event", "old", "完成", 1, 100)
        val state = SessionState(recentCompletions = listOf(event))
        val hit = inserted.copy(permissionMode = PermissionMode.ReadOnly)
        val merged = SessionReducer.mergeSessionPage(state, page(listOf(hit), 1, 0, 10), search)
        assertEquals(listOf(event), merged.recentCompletions)
        assertEquals(hit, merged.sessions[merged.searchPages.getValue(search).ids.single()])
        assertTrue(merged.workspacePages.isEmpty())
    }

    @Test
    fun newerResponseToAnOffsetRestartsWorkspacePageFromZeroWithoutSkippingRows() = runBlocking {
        val old = SessionReducer.mergeSessionPage(SessionState(listRevision = 8), page(sessions, 8, 0, 10), workspace)
        val expected = listOf(inserted) + sessions.toMutableList().apply { removeAt(3); add(2, removeAt(13)) }
        val calls = mutableListOf<Pair<Int, Int>>()
        val refreshed = loadSessionWindow(workspace, old.workspacePages[workspace], 0, SessionPageLoad.More, { 8 }) { offset, limit ->
            calls += offset to limit
            page(expected, 9, offset, limit)
        }
        val merged = SessionReducer.mergeSessionPage(old.copy(listRevision = 9), refreshed, workspace)
        assertEquals(listOf(10 to 10, 0 to 20), calls)
        assertEquals(expected.take(20).map(Session::id), merged.workspacePages[workspace]?.ids)
        assertEquals(9L, merged.workspacePages[workspace]?.revision)
    }

    @Test
    fun changedSummaryRestartsSearchAndRebuildsMoreThanFiftyRowsWithoutLosingWindowHeight() = runBlocking {
        val initial = SessionReducer.mergeSessionPage(SessionState(listRevision = 2), page(sessions, 2, 0, 60), search)
        val expected = listOf(inserted) + sessions.drop(1)
        val calls = mutableListOf<Pair<Int, Int>>()
        val refreshed = loadSessionWindow(search, initial.searchPages[search], 0, SessionPageLoad.More, { 3 }) { offset, limit ->
            calls += offset to limit
            page(expected, 3, offset, limit)
        }
        val merged = SessionReducer.mergeSessionPage(initial.copy(listRevision = 3), refreshed, search)
        assertEquals(listOf(0 to 50, 50 to 20), calls)
        assertEquals(expected.take(70).map(Session::id), merged.searchPages[search]?.ids)
        assertEquals(70, merged.searchPages[search]?.nextOffset)
    }

    @Test
    fun revisionChangeWhileRebuildingMultiplePagesDiscardsPartiallyFetchedData() = runBlocking {
        val old = LoadedSessions(sessions.take(55).map(Session::id), sessions.size, 55, true, revision = 1)
        val latest = listOf(inserted) + sessions
        var revision = 2L
        val offsets = mutableListOf<Int>()
        val refreshed = loadSessionWindow(workspace, old, 0, SessionPageLoad.More, { revision }) { offset, limit ->
            offsets += offset
            if (offsets.size == 2) revision = 3L
            page(if (revision == 3L) latest else sessions, revision, offset, limit)
        }
        assertEquals(listOf(0, 50, 0, 50), offsets)
        assertEquals(latest.take(65), refreshed.sessions)
        assertEquals(3L, refreshed.revision)
    }

    @Test
    fun visibleWorkspaceAndReopenedCachedSearchRefreshFromZeroWithoutGrowingTheirWindows() = runBlocking {
        val collapsed = SessionPageKey("w2", SessionFilter.All)
        val bare = SessionState(listRevision = 11)
        val workspaceLoaded = SessionReducer.mergeSessionPage(bare, page(sessions, 11, 0, 15), workspace)
        val withCollapsed = SessionReducer.mergeSessionPage(workspaceLoaded, page(sessions, 11, 0, 5), collapsed)
        val ready = SessionReducer.mergeSessionPage(withCollapsed, page(sessions, 11, 0, 65), search)
        val stale = ready.copy(listRevision = 12)
        val updated = listOf(inserted) + sessions
        val calls = mutableListOf<Triple<SessionPageKey, Int, Int>>()
        var state = stale

        // The search stays cached when its query is cleared and only refreshes when re-entered.
        assertTrue(visibleSessionRefreshes(ready, listOf(workspace, search)) { null }.isEmpty())
        assertTrue(visibleSessionRefreshes(stale, emptyList()) { null }.isEmpty())
        val visibleWorkspaces = visibleSessionRefreshes(state, listOf(workspace)) { null }
        assertEquals(listOf(workspace), visibleWorkspaces)
        val reenteredSearch = visibleSessionRefreshes(state, listOf(search)) { null }
        assertEquals(listOf(search), reenteredSearch)
        for (key in visibleWorkspaces + reenteredSearch) {
            val priorWindow = requireNotNull(state.sessionPage(key))
            val refreshed = loadSessionWindow(key, priorWindow, 0, SessionPageLoad.Refresh, { state.listRevision }) { offset, limit ->
                assertSame(priorWindow, state.sessionPage(key))
                calls += Triple(key, offset, limit)
                page(updated, 12, offset, limit)
            }
            state = SessionReducer.mergeSessionPage(state, refreshed, key)
            assertEquals(updated.take(priorWindow.nextOffset).map(Session::id), state.sessionPage(key)?.ids)
            assertEquals(priorWindow.nextOffset, state.sessionPage(key)?.nextOffset)
        }
        assertEquals(listOf(Triple(workspace, 0, 15), Triple(search, 0, 50), Triple(search, 50, 15)), calls)
        assertSame(stale.workspacePages[collapsed], state.workspacePages[collapsed])
        assertTrue(visibleSessionRefreshes(state, listOf(workspace, search)) { null }.isEmpty())
    }

    @Test
    fun compactWorkspaceRefillsItsFiveRowSeedAfterTheFirstOfSevenSessionsIsDeleted() = runBlocking {
        val history = sessions.take(7).asReversed()
        val initial = SessionReducer.replaceSnapshot(SessionState(), Snapshot(
            sessions = history.take(5),
            sessionTotal = 7,
            listRevision = 11,
            workspaceSessionTotals = mapOf("w1" to 7),
        ), latestSeq = 0)
        assertEquals(11L, initial.snapshotListRevision)
        assertTrue(visibleSessionRefreshes(initial, listOf(workspace)) { null }.isEmpty())
        val deleted = SessionReducer.apply(initial, AppFrame.Event(1, "core.session_deleted",
            WireJson.encodeToJsonElement(SessionDeleted(history.first().id)).jsonObject))
        val advanced = SessionReducer.apply(deleted, AppFrame.Event(2, "mobile.summary_updated",
            WireJson.encodeToJsonElement(MobileSummaryUpdated(6, 12, mapOf("w1" to 6), emptyMap())).jsonObject))

        assertEquals(11L, advanced.snapshotListRevision)
        assertNull(advanced.sessionPage(workspace))
        val seed = advanced.workspaceSeed("w1", SessionFilter.All)
        assertEquals(history.subList(1, 5), seed)
        assertEquals(listOf(workspace), visibleSessionRefreshes(advanced, listOf(workspace)) { null })
        val calls = mutableListOf<Pair<Int, Int>>()
        val refreshed = loadSessionWindow(workspace, advanced.sessionPage(workspace), seed.size, SessionPageLoad.Refresh,
            { advanced.listRevision }) { offset, limit ->
            calls += offset to limit
            assertEquals(seed, advanced.workspaceSeed("w1", SessionFilter.All))
            page(history.drop(1), 12, offset, limit)
        }

        val merged = SessionReducer.mergeSessionPage(advanced, refreshed, workspace)
        assertEquals(listOf(0 to 5), calls)
        assertEquals(history.subList(1, 6).map(Session::id), merged.workspacePages[workspace]?.ids)
        assertEquals(12L, merged.workspacePages[workspace]?.revision)
        assertTrue(visibleSessionRefreshes(merged, listOf(workspace)) { null }.isEmpty())
    }

    @Test
    fun visibleRefreshWaitsForInFlightRequestAndDoesNotLoopAfterFailureOfSameRevision() {
        val initial = SessionReducer.mergeSessionPage(SessionState(listRevision = 1), page(sessions, 1, 0, 10), search)
        val changed = initial.copy(listRevision = 2)
        assertTrue(visibleSessionRefreshes(changed, listOf(search)) { SessionPageRequest(loading = true) }.isEmpty())
        val failed = SessionPageRequest(loading = false, error = "超时", failedRevision = 2)
        assertTrue(visibleSessionRefreshes(changed, listOf(search)) { failed }.isEmpty())
        assertEquals(listOf(search), visibleSessionRefreshes(changed.copy(listRevision = 3), listOf(search)) { failed })
    }

    @Test
    fun legacyLocalPaginationClampsLimitToBridgeBounds() {
        val state = SessionState(sessions = sessions.associateBy(Session::id))
        val lower = state.localSessionPage("w1", SessionFilter.All, null, 0, 0)
        assertEquals(1, lower.sessions.size)
        assertEquals(1, lower.nextOffset)
        val upper = state.localSessionPage("w1", SessionFilter.All, null, 5, Int.MAX_VALUE)
        assertEquals(50, upper.sessions.size)
        assertEquals(55, upper.nextOffset)
        assertTrue(upper.hasMore)
    }

    @Test
    fun compactSeedStopsAtFiveAndHistoricalSearchResultsDoNotStandInForTheSeed() = runBlocking {
        val compact = SessionReducer.replaceSnapshot(SessionState(), Snapshot(sessions = sessions.take(8), sessionTotal = 9), 1)
        val historical = sessions.last().copy(workspaceId = "archive")
        val indexed = SessionReducer.mergeSessionPage(compact, page(listOf(historical), 0, 0, 1), search)
        assertEquals(sessions.take(8).asReversed().take(5), indexed.workspaceSeed("w1", SessionFilter.All))
        assertTrue(indexed.workspaceSeed("archive", SessionFilter.All).isEmpty())
        val cold = SessionPageKey("archive", SessionFilter.All)
        val calls = mutableListOf<Pair<Int, Int>>()
        val first = loadSessionWindow(cold, null, 0, SessionPageLoad.Initial, { 0 }) { offset, limit ->
            calls += offset to limit
            page(sessions, 0, offset, limit)
        }
        val window = LoadedSessions(first.sessions.map(Session::id), first.total, first.nextOffset, first.hasMore)
        loadSessionWindow(cold, window, 0, SessionPageLoad.More, { 0 }) { offset, limit ->
            calls += offset to limit
            page(sessions, 0, offset, limit)
        }
        loadSessionWindow(workspace, null, 5, SessionPageLoad.More, { 0 }) { offset, limit ->
            calls += offset to limit
            page(sessions, 0, offset, limit)
        }
        assertEquals(listOf(0 to 5, 5 to 10, 0 to 15), calls)
    }

    @Test
    fun requestsDeduplicateOnlyIdenticalInFlightHostWorkspaceFilterAndSearch() = runBlocking {
        val requests = SessionPageRequests(this)
        val release = CompletableDeferred<Unit>()
        val callKeys = mutableListOf<SessionPageRequestKey>()
        val distinct = listOf(
            SessionPageRequestKey("mac-a", workspace),
            SessionPageRequestKey("mac-b", workspace),
            SessionPageRequestKey("mac-a", workspace.copy(workspaceId = "w2")),
            SessionPageRequestKey("mac-a", workspace.copy(filter = SessionFilter.Running)),
            SessionPageRequestKey("mac-a", search),
            SessionPageRequestKey("mac-a", search.copy(query = "历史")),
        )
        for (key in distinct + distinct) requests.launch(key) { callKeys += key; release.await() }
        yield()
        assertEquals(distinct, callKeys)
        assertTrue(requests.state.value.values.all(SessionPageRequest::loading))
        release.complete(Unit)
        yield()
        assertTrue(requests.state.value.isEmpty())
        requests.launch(distinct.first()) { callKeys += distinct.first() }
        yield()
        assertEquals(distinct + distinct.first(), callKeys)
    }

    @Test
    fun snapshotResetClearsHostErrorsAndIgnoresCompletionFromInterruptedRequests() = runBlocking {
        val requests = SessionPageRequests(this)
        val workspaceKey = SessionPageRequestKey("mac-a", workspace)
        val searchKey = SessionPageRequestKey("mac-a", search)
        val otherHost = SessionPageRequestKey("mac-b", search)
        val stale = CompletableDeferred<Unit>()
        val fresh = CompletableDeferred<Unit>()
        requests.launch(searchKey, 8) { throw IOException("旧搜索超时") }
        requests.launch(otherHost, 8) { throw IOException("另一台主机超时") }
        requests.launch(workspaceKey, 8) { stale.await(); throw IOException("旧连接关闭") }
        yield()
        assertEquals("旧搜索超时", requests.state.value[searchKey]?.error)
        assertTrue(requests.state.value[workspaceKey]?.loading == true)

        requests.resetHost("mac-a")
        assertEquals(setOf(otherHost), requests.state.value.keys)
        requests.launch(workspaceKey, 8) { fresh.await() }
        yield()
        stale.complete(Unit)
        yield()
        assertTrue(requests.state.value[workspaceKey]?.loading == true)
        assertNull(requests.state.value[workspaceKey]?.error)
        fresh.complete(Unit)
        yield()
        assertEquals(setOf(otherHost), requests.state.value.keys)
    }

    @Test
    fun firstHomeSelectionUsesRecentActivityEvenIfAnOlderSessionIsPending() = runBlocking {
        val old = sessions.first()
        val latest = sessions[1]
        val current = SessionReducer.replaceSnapshot(SessionState(), Snapshot(
            sessions = listOf(old, latest),
            pendingApprovals = listOf(PendingApproval("approval", old.id, "turn", "等待处理")),
        ), 1)
        assertEquals(latest, resolveHomeSession(current, null, { error("首次启动不查找旧 ID") }) {
            newestHomeSession(current) { _, _ -> error("快照中已有最新会话") }
        })
        val compact = current.copy(
            listRevision = 1, sessionTotal = 3, workspaceActivity = mapOf("w1" to WorkspaceActivity(latestUpdatedAtMs = 100)),
        )
        assertEquals(inserted, newestHomeSession(compact) { workspaceId, offset ->
            assertEquals("w1", workspaceId)
            page(listOf(old, latest, inserted), 1, offset, 2)
        })
    }

    @Test
    fun rememberedSessionFallbackRequiresAbsenceAndPropagatesTemporaryFailure() = runBlocking {
        val current = SessionReducer.replaceSnapshot(SessionState(), Snapshot(sessions = sessions.take(8)), 1)
        val timeout = IOException("主机响应超时")
        val result = runCatching {
            resolveHomeSession(current, "remembered", { throw timeout }) { error("查找失败不能回退") }
        }
        assertSame(timeout, result.exceptionOrNull())
        assertEquals(sessions.first(), resolveHomeSession(current, "remembered", { null }) { sessions.first() })
        assertEquals(sessions.first(), resolveHomeSession(current, sessions.first().id, { error("快照中已有会话") }) {
            error("有效的记忆会话优先于最近会话")
        })
        val empty = current.copy(sessionTotal = 0)
        assertNull(resolveHomeSession(empty, "remembered", { error("主机已确认为空") }) { error("无会话可查") })
        assertFalse(current.searchPages.containsKey(search))
    }

    private fun page(items: List<Session>, revision: Long, offset: Int, limit: Int): SessionPage {
        val entries = items.drop(offset).take(limit)
        val next = offset + entries.size
        return SessionPage(entries, items.size, offset, next, next < items.size, revision)
    }
}
