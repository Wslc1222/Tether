package xyz.tether.mobile

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

internal const val MAX_SESSION_PAGE_SIZE = 50
internal const val SESSION_REFRESH_DEBOUNCE_MS = 300L

internal enum class SessionPageLoad { Initial, More, Refresh }

internal data class SessionPageRequestKey(val hostKey: String, val page: SessionPageKey)
internal data class SessionPageRequest(val loading: Boolean, val error: String? = null, val failedRevision: Long? = null)

internal class SessionPageRequests(private val scope: CoroutineScope) {
    private val _state = MutableStateFlow(emptyMap<SessionPageRequestKey, SessionPageRequest>())
    val state = _state.asStateFlow()

    // Requests run on the endpoint's main-thread scope, independent of the drawer and its items.
    fun launch(key: SessionPageRequestKey, revision: Long? = null, load: suspend () -> Unit) {
        scope.launch {
            if (_state.value[key]?.loading == true) return@launch
            val request = SessionPageRequest(loading = true)
            _state.value = _state.value + (key to request)
            var error: String? = null
            try {
                remoteAction({ error = it }, load)
            } finally {
                if (_state.value[key] === request) {
                    val message = error
                    _state.value = if (message == null) _state.value - key
                    else _state.value + (key to SessionPageRequest(loading = false, error = message, failedRevision = revision))
                }
            }
        }
    }

    fun resetHost(hostKey: String) {
        _state.value = _state.value.filterKeys { it.hostKey != hostKey }
    }
}

internal fun SessionState.needsSessionPageRefresh(key: SessionPageKey): Boolean {
    sessionPage(key)?.let { return it.needsRefresh(listRevision) }
    val workspaceId = key.workspaceId ?: return false
    // A list revision can change the membership or order of a compact seed, even if its size is unchanged.
    return key.query == null && listRevision != 0L && listRevision != snapshotListRevision && workspaceFilterTotal(workspaceId, key.filter) > 0
}

internal fun visibleSessionRefreshes(
    state: SessionState,
    visibleKeys: List<SessionPageKey>,
    requestFor: (SessionPageKey) -> SessionPageRequest?,
): List<SessionPageKey> = visibleKeys.filter { key ->
    val request = requestFor(key)
    state.needsSessionPageRefresh(key) && request?.loading != true && request?.failedRevision != state.listRevision
}

internal suspend fun loadSessionWindow(
    key: SessionPageKey,
    window: LoadedSessions?,
    seedCount: Int,
    load: SessionPageLoad,
    latestRevision: () -> Long,
    fetch: suspend (offset: Int, limit: Int) -> SessionPage,
): SessionPage {
    val initialSize = if (key.query == null) INITIAL_WORKSPACE_PAGE_SIZE else SESSION_PAGE_SIZE
    val displayed = maxOf(seedCount, window?.nextOffset ?: 0)
    val target = when (load) {
        SessionPageLoad.Initial -> initialSize
        SessionPageLoad.More -> displayed + SESSION_PAGE_SIZE
        SessionPageLoad.Refresh -> if (window == null) maxOf(initialSize, displayed) else displayed.takeIf { it > 0 } ?: initialSize
    }
    var start = if (load == SessionPageLoad.More && window != null && !window.needsRefresh(latestRevision())) window.nextOffset else 0

    // A desktop update may land between any two requests. Discard the incomplete window and start over.
    repeat(3) {
        var offset = start
        var revision = window?.revision?.takeIf { start > 0 }
        val sessions = mutableListOf<Session>()
        do {
            val page = fetch(offset, (target - offset).coerceIn(1, MAX_SESSION_PAGE_SIZE))
            val knownRevision = latestRevision()
            if ((revision != null && revision != page.revision) ||
                (knownRevision != 0L && page.revision < knownRevision)
            ) break
            check(page.offset == offset && (!page.hasMore || page.nextOffset > offset)) { "主机返回了无效的会话分页" }
            sessions += page.sessions
            revision = page.revision
            offset = page.nextOffset
            if (!page.hasMore || offset >= target) {
                return page.copy(sessions = sessions.distinctBy(Session::id), offset = start)
            }
        } while (true)
        start = 0
    }
    error("会话列表正在更新，请重试")
}

internal suspend fun resolveHomeSession(
    state: SessionState,
    rememberedId: String?,
    find: suspend (String) -> Session?,
    newest: suspend () -> Session?,
): Session? {
    if (state.totalSessions == 0) return null
    val remembered = rememberedId?.let { state.sessions[it] ?: find(it) }
    return remembered ?: newest()
}

internal suspend fun newestHomeSession(
    state: SessionState,
    fetch: suspend (workspaceId: String?, offset: Int) -> SessionPage,
): Session? {
    var newest = state.sessions.values.minWithOrNull(recentSessions)
    val workspaces = state.workspaceActivity.entries.sortedByDescending { it.value.latestUpdatedAtMs }
    // Compact snapshots may fill a recent workspace's seed with older running or pending sessions.
    val candidates = if (workspaces.isEmpty() && newest == null && state.totalSessions > 0) listOf(null to Long.MAX_VALUE)
    else workspaces.map { (id, activity) -> id to activity.latestUpdatedAtMs }
    for ((workspaceId, latest) in candidates) {
        if (newest != null && newest.displayTimestamp >= latest) break
        var offset = 0
        do {
            val page = fetch(workspaceId, offset)
            val candidate = page.sessions.minWithOrNull(recentSessions)
            if (candidate != null && (newest == null || recentSessions.compare(candidate, newest) < 0)) newest = candidate
            if (!page.hasMore || page.nextOffset <= offset || (newest != null && newest.displayTimestamp >= latest)) break
            offset = page.nextOffset
        } while (true)
    }
    return newest
}
