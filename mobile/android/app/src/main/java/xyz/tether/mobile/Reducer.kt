package xyz.tether.mobile

import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

const val TIMELINE_WINDOW_SIZE = 100
internal const val INITIAL_WORKSPACE_PAGE_SIZE = 5
internal const val SESSION_PAGE_SIZE = 10

enum class SessionFilter(val wire: String, val label: String) {
    All("all", "全部"), Pending("pending", "待处理"), Running("running", "运行中");

    fun matches(session: Session, pendingIds: Set<String>): Boolean = when (this) {
        All -> true
        Pending -> session.id in pendingIds
        Running -> session.status == SessionStatus.Running
    }
}

data class SessionPageKey(val workspaceId: String?, val filter: SessionFilter, val query: String? = null)

data class LoadedSessions(
    val ids: List<String>, val total: Int, val nextOffset: Int, val hasMore: Boolean, val revision: Long = 0,
) {
    fun needsRefresh(listRevision: Long): Boolean = listRevision != 0L && revision != listRevision
}

internal val Session.displayTimestamp: Long get() = maxOf(createdAtMs, updatedAtMs, lastAttentionAtMs ?: 0L)
internal val recentSessions = compareByDescending(Session::displayTimestamp).thenBy(Session::id)
internal fun drawerSessionOrder(pendingIds: Set<String>): Comparator<Session> =
    compareByDescending<Session> { it.id in pendingIds }
        .thenByDescending { it.status == SessionStatus.Running }
        .then(recentSessions)

data class TimelineWindow(
    val sessionId: String,
    val events: List<SessionEvent> = emptyList(),
    val hasOlder: Boolean = false,
    val hasNewer: Boolean = false,
    val historyLoaded: Boolean = true,
)

data class RecentCompletion(
    val eventId: String, val sessionId: String, val summary: String,
    val changedFilesCount: Int, val timestampMs: Long,
)

internal fun SessionState.clearCompletions() = copy(recentCompletions = emptyList())

data class SessionState(
    val plugins: List<PluginSummary> = emptyList(),
    val pluginGenerations: Map<String,Long> = emptyMap(),
    val pluginViews: Map<PluginSlot, kotlinx.serialization.json.JsonObject> = emptyMap(),
    val pendingSurfaces: List<PluginEvent> = emptyList(),
    val latestSeq: Long = 0,
    val streamId: String? = null,
    val recentCompletions: List<RecentCompletion> = emptyList(),
    val snapshotGeneration: Long = 0,
    // 刷新中断后，即使重连游标没变也必须使用认证随附的新快照。
    val snapshotInvalidated: Boolean = false,
    val workspaces: List<Workspace> = emptyList(),
    val workspaceGroups: List<WorkspaceGroup> = emptyList(),
    val sessions: Map<String, Session> = emptyMap(),
    val drawerSeedIds: Set<String> = emptySet(),
    val sessionTotal: Int? = null,
    val listRevision: Long = 0,
    val snapshotListRevision: Long = 0,
    val hasAuthoritativeSummary: Boolean = false,
    val workspaceSessionTotals: Map<String, Int> = emptyMap(),
    val workspaceActivity: Map<String, WorkspaceActivity> = emptyMap(),
    val workspacePages: Map<SessionPageKey, LoadedSessions> = emptyMap(),
    val searchPages: Map<SessionPageKey, LoadedSessions> = emptyMap(),
    val runners: List<RunnerInfo> = emptyList(),
    val accounts: List<RunnerAccountInfo> = emptyList(),
    val bots: List<BotDescriptor> = emptyList(),
    val botStatuses: List<BotStatus> = emptyList(),
    val approvals: Map<String, PendingApproval> = emptyMap(),
    val questions: Map<String, PendingUserQuestion> = emptyMap(),
    val usages: Map<String, SessionUsage> = emptyMap(),
    val permissionMode: PermissionMode = PermissionMode.CliDefault,
    val timeline: TimelineWindow? = null,
) {
    val pendingSessionIds: Set<String> get() = approvals.keys + questions.keys
    val pendingCount: Int get() = approvals.size + questions.keys.count { it !in approvals }
    val totalSessions: Int get() = sessionTotal ?: sessions.size

    internal fun needsTimeline(sessionId: String): Boolean = timeline?.let { it.sessionId != sessionId || !it.historyLoaded } ?: true

    internal fun sessionPage(key: SessionPageKey): LoadedSessions? =
        if (key.query == null) workspacePages[key] else searchPages[key]

    fun workspaceTotal(id: String): Int = workspaceSessionTotals[id]
        ?: if (hasAuthoritativeSummary) 0 else sessions.values.count { it.workspaceId == id }

    fun activity(id: String): WorkspaceActivity = workspaceActivity[id] ?: run {
        if (hasAuthoritativeSummary) return WorkspaceActivity()
        val entries = sessions.values.filter { it.workspaceId == id }
        val pending = pendingSessionIds
        WorkspaceActivity(
            pending = entries.count { it.id in pending },
            running = entries.count { it.status == SessionStatus.Running },
            latestUpdatedAtMs = entries.maxOfOrNull(Session::displayTimestamp) ?: 0,
        )
    }

    internal fun defaultWorkspaceExpanded(id: String, currentWorkspaceId: String?): Boolean {
        val activity = activity(id)
        return id == currentWorkspaceId || activity.pending > 0 || activity.running > 0
    }

    internal fun workspaceFilterTotal(id: String, filter: SessionFilter): Int = when (filter) {
        SessionFilter.All -> workspaceTotal(id)
        SessionFilter.Pending -> activity(id).pending
        SessionFilter.Running -> activity(id).running
    }

    internal fun workspaceSeed(id: String, filter: SessionFilter): List<Session> {
        val pending = pendingSessionIds
        return drawerSeedIds.asSequence().mapNotNull(sessions::get).filter { it.workspaceId == id && filter.matches(it, pending) }
            .sortedWith(drawerSessionOrder(pending)).take(INITIAL_WORKSPACE_PAGE_SIZE).toList()
    }

    internal fun localSessionPage(workspaceId: String?, filter: SessionFilter, query: String?, offset: Int, limit: Int): SessionPage {
        val pending = pendingSessionIds
        val workspaceNames = workspaces.associate { it.id to it.name }
        val botNames = bots.associate { it.id to it.displayName }
        val matches = sessions.values.asSequence().filter {
            (workspaceId == null || it.workspaceId == workspaceId) && filter.matches(it, pending) &&
                (query.isNullOrBlank() || listOfNotNull(it.title, it.runnerId, it.model, workspaceNames[it.workspaceId], botNames[it.origin.botId])
                    .any { field -> field.contains(query, ignoreCase = true) })
        }.sortedWith(drawerSessionOrder(pending)).toList()
        val entries = matches.drop(offset).take(limit.coerceIn(1, MAX_SESSION_PAGE_SIZE))
        val next = offset + entries.size
        return SessionPage(entries, matches.size, offset, next, next < matches.size)
    }
}

object SessionReducer {
    fun replaceSnapshot(current: SessionState, snapshot: Snapshot, latestSeq: Long, streamId: String? = null): SessionState {
        val sessions = snapshot.sessions.associateBy(Session::id)
        return SessionState(
            latestSeq = latestSeq,
            streamId = streamId,
            snapshotGeneration = current.snapshotGeneration + 1,
            plugins = snapshot.plugins,
            workspaces = snapshot.workspaces,
            workspaceGroups = snapshot.workspaceGroups,
            sessions = sessions,
            drawerSeedIds = sessions.keys,
            sessionTotal = snapshot.sessionTotal,
            listRevision = snapshot.listRevision,
            snapshotListRevision = snapshot.listRevision,
            hasAuthoritativeSummary = snapshot.listRevision != 0L,
            workspaceSessionTotals = snapshot.workspaceSessionTotals,
            workspaceActivity = snapshot.workspaceActivity,
            runners = snapshot.runners,
            accounts = snapshot.accounts,
            bots = snapshot.bots,
            botStatuses = snapshot.botStatuses,
            approvals = snapshot.pendingApprovals.associateBy(PendingApproval::sessionId),
            questions = snapshot.pendingQuestions.associateBy(PendingUserQuestion::sessionId),
            usages = sessions.values.mapNotNull { session -> session.usage?.let { session.id to it } }.toMap() + snapshot.usages,
            permissionMode = snapshot.permissionMode,
        )
    }

    fun authenticate(current: SessionState, auth: AppFrame.Ok, sinceSeq: Long): SessionState {
        val sameStream = auth.streamId != null && current.streamId != null && auth.streamId == current.streamId
        if (current.snapshotInvalidated || !sameStream || current.latestSeq != sinceSeq || auth.latestSeq < sinceSeq) {
            return replaceSnapshot(current, auth.snapshot, auth.latestSeq, auth.streamId)
        }
        val recovered = if (auth.latestSeq == sinceSeq) current else {
            var expected = sinceSeq
            val replay = auth.missedEvents
            if (!replay.all { it.seq == ++expected } || expected != auth.latestSeq) {
                return replaceSnapshot(current, auth.snapshot, auth.latestSeq, auth.streamId)
            }
            replay.fold(current, ::apply)
        }
        val snapshot = auth.snapshot
        return recovered.withPlugins(snapshot.plugins).copy(
            pluginViews = emptyMap(),
            pendingSurfaces = emptyList(),
            permissionMode = snapshot.permissionMode,
            sessionTotal = snapshot.sessionTotal,
            listRevision = snapshot.listRevision,
            hasAuthoritativeSummary = recovered.hasAuthoritativeSummary || snapshot.listRevision != 0L,
            workspaceSessionTotals = snapshot.workspaceSessionTotals,
            workspaceActivity = snapshot.workspaceActivity,
        )
    }

    fun mergeSessionPage(current: SessionState, page: SessionPage, key: SessionPageKey? = null): SessionState {
        val window = key?.let(current::sessionPage)
        if (page.offset > 0 && (window == null || window.revision != page.revision || window.nextOffset != page.offset)) return current
        if (page.revision != 0L && page.revision < current.listRevision) return current
        val sessions = current.sessions.toMutableMap()
        val usages = current.usages.toMutableMap()
        for (session in page.sessions) {
            val existing = sessions[session.id]
            if (existing == null || session.updatedAtMs > existing.updatedAtMs ||
                (page.revision != 0L && session.updatedAtMs == existing.updatedAtMs)
            ) sessions[session.id] = session
            session.usage?.let { if (it.updatedAtMs >= (usages[session.id]?.updatedAtMs ?: 0)) usages[session.id] = it }
        }
        val merged = current.copy(sessions = sessions, usages = usages)
        if (key == null) return merged
        val previous = window?.ids.orEmpty().takeIf { page.offset > 0 }.orEmpty()
        val loaded = LoadedSessions((previous + page.sessions.map(Session::id)).distinct(), page.total, page.nextOffset, page.hasMore, page.revision)
        if (key.query != null) return merged.copy(searchPages = current.searchPages + (key to loaded))
        return merged.copy(
            workspacePages = current.workspacePages + (key to loaded),
            workspaceSessionTotals = if (!current.hasAuthoritativeSummary && page.revision == 0L &&
                key.workspaceId != null && key.filter == SessionFilter.All
            ) {
                current.workspaceSessionTotals + (key.workspaceId to page.total)
            } else current.workspaceSessionTotals,
        )
    }

    fun upsertLiveSession(current: SessionState, session: Session): SessionState {
        val usage = session.usage
        val workspace = session.workspaceId
        val total = current.workspaceSessionTotals[workspace]
        // Compact snapshots can omit old sessions. A later creation time identifies a new one.
        val created = !current.hasAuthoritativeSummary && session.id !in current.sessions &&
            session.createdAtMs > current.activity(workspace).latestUpdatedAtMs
        return current.copy(
            sessions = current.sessions + (session.id to session),
            drawerSeedIds = current.drawerSeedIds + session.id,
            usages = if (usage != null && usage.updatedAtMs >= (current.usages[session.id]?.updatedAtMs ?: 0)) {
                current.usages + (session.id to usage)
            } else current.usages,
            sessionTotal = current.sessionTotal?.let { if (created) it + 1 else it },
            workspaceSessionTotals = if (total != null && created) current.workspaceSessionTotals + (workspace to total + 1)
            else current.workspaceSessionTotals,
        )
    }

    fun apply(current: SessionState, frame: AppFrame.Event): SessionState {
        if (!frame.acceptsAfter(current.latestSeq)) return current
        if (frame.isLivePluginEvent) return current.pluginEvent(frame.event, frame.payload as PluginEvent)
        val next = when (val event = frame.payload) {
            is MobileSummaryUpdated -> current.copy(
                listRevision = event.listRevision,
                hasAuthoritativeSummary = true,
                sessionTotal = event.sessionTotal,
                workspaceSessionTotals = event.workspaceSessionTotals,
                workspaceActivity = event.workspaceActivity,
            )
            is SessionUpdated -> upsertLiveSession(current, event.session)
            is SessionDeleted -> current.copy(
                recentCompletions = current.recentCompletions.filterNot { it.sessionId == event.sessionId },
                sessions = current.sessions - event.sessionId,
                drawerSeedIds = current.drawerSeedIds - event.sessionId,
                sessionTotal = if (current.hasAuthoritativeSummary) current.sessionTotal else current.sessionTotal?.let { (it - 1).coerceAtLeast(0) },
                workspaceSessionTotals = current.sessions[event.sessionId]?.workspaceId?.takeUnless { current.hasAuthoritativeSummary }?.let { id ->
                    current.workspaceSessionTotals[id]?.let { current.workspaceSessionTotals + (id to (it - 1).coerceAtLeast(0)) }
                } ?: current.workspaceSessionTotals,
                workspacePages = current.workspacePages.mapValues { (_, page) -> page.removeSession(event.sessionId) },
                searchPages = current.searchPages.mapValues { (_, page) -> page.removeSession(event.sessionId) },
                approvals = current.approvals - event.sessionId,
                questions = current.questions - event.sessionId,
                usages = current.usages - event.sessionId,
                timeline = current.timeline?.takeUnless { it.sessionId == event.sessionId },
            )
            is SessionEventAppended -> {
                val timeline = current.timeline
                val entry = event.event
                val completed = entry.kind as? SessionEventKind.Completed
                val next = if (completed == null || current.recentCompletions.any { it.eventId == entry.id }) current
                else current.copy(recentCompletions = (listOf(RecentCompletion(
                    entry.id, entry.sessionId, completed.summary, completed.changedFiles.size, entry.timestampMs,
                )) + current.recentCompletions).take(20))
                if (timeline == null || timeline.sessionId != entry.sessionId || timeline.hasNewer ||
                    timeline.events.any { it.id == entry.id }
                ) {
                    next
                } else {
                    next.copy(
                        timeline = timeline.copy(
                            events = timeline.events + entry,
                        ),
                    )
                }
            }
            is UsageUpdated -> current.copy(usages = current.usages + (event.sessionId to event.usage))
            is AccountUpdated -> current.copy(accounts = current.accounts.upsert(event.account, RunnerAccountInfo::runnerId))
            is RunnersUpdated -> {
                val retained = event.runners.mapTo(HashSet(), RunnerInfo::id)
                current.copy(runners = event.runners, accounts = current.accounts.filter { it.runnerId in retained })
            }
            is WorkspaceChanged -> {
                val retained = event.workspaces.mapTo(HashSet(), Workspace::id)
                val removedWorkspaces = current.workspaces.map(Workspace::id).filter { it !in retained }.toSet()
                val removedSessions = current.sessions.values
                    .filter { it.workspaceId in removedWorkspaces }
                    .map(Session::id)
                    .toSet()
                current.copy(
                    workspaces = event.workspaces,
                    workspaceGroups = event.workspaceGroups,
                    workspaceSessionTotals = if (current.hasAuthoritativeSummary) current.workspaceSessionTotals
                    else current.workspaceSessionTotals.filterKeys { it in retained },
                    workspaceActivity = if (current.hasAuthoritativeSummary) current.workspaceActivity
                    else current.workspaceActivity.filterKeys { it in retained },
                    workspacePages = current.workspacePages.filterKeys { it.workspaceId == null || it.workspaceId in retained },
                    sessions = current.sessions - removedSessions,
                    drawerSeedIds = current.drawerSeedIds - removedSessions,
                    approvals = current.approvals - removedSessions,
                    questions = current.questions - removedSessions,
                    usages = current.usages - removedSessions,
                    timeline = current.timeline?.takeUnless { it.sessionId in removedSessions },
                )
            }
            is PermissionModeUpdated -> current.copy(permissionMode = event.mode)
            is ApprovalUpdated -> current.copy(
                approvals = if (event.approval == null) current.approvals - event.sessionId
                else current.approvals + (event.sessionId to event.approval),
            )
            is QuestionUpdated -> current.copy(
                questions = if (event.question == null) current.questions - event.sessionId
                else current.questions + (event.sessionId to event.question),
            )
            is BotStatusChanged -> current.copy(botStatuses = current.botStatuses.upsert(event.status, BotStatus::botId))
            is PluginEvent -> current.pluginEvent(frame.event, event)
            EventPayload.Ignored -> current
        }
        if (next.hasAuthoritativeSummary) return next.copy(latestSeq = frame.seq)
        val changedId = when (val event = frame.payload) {
            is SessionUpdated -> event.session.id
            is SessionDeleted -> event.sessionId
            is ApprovalUpdated -> event.sessionId
            is QuestionUpdated -> event.sessionId
            else -> null
        }
        val previous = current.sessions[changedId]
        val session = next.sessions[changedId]
        val workspace = session?.workspaceId ?: previous?.workspaceId
        val activity = next.workspaceActivity[workspace]
        val updated = if (activity != null && workspace != null && changedId != null) {
            val wasPending = previous != null && (changedId in current.approvals || changedId in current.questions)
            val isPending = session != null && (changedId in next.approvals || changedId in next.questions)
            val wasRunning = previous?.status == SessionStatus.Running
            val isRunning = session?.status == SessionStatus.Running
            next.copy(workspaceActivity = next.workspaceActivity + (workspace to activity.copy(
                pending = (activity.pending + isPending.compareTo(wasPending)).coerceAtLeast(0),
                running = (activity.running + isRunning.compareTo(wasRunning)).coerceAtLeast(0),
                latestUpdatedAtMs = maxOf(activity.latestUpdatedAtMs, session?.displayTimestamp ?: 0),
            )))
        } else next
        return updated.copy(latestSeq = frame.seq)
    }

    fun mergeNewestTimeline(current: TimelineWindow?, fetched: TimelineWindow): TimelineWindow {
        if (current == null || current.sessionId != fetched.sessionId || current.hasNewer) return fetched
        val fetchedIds = fetched.events.mapTo(HashSet(), SessionEvent::id)
        val lastOverlap = current.events.indexOfLast { it.id in fetchedIds }
        val lastFetched = fetched.events.lastOrNull()
        val tail = when {
            lastOverlap >= 0 -> current.events.drop(lastOverlap + 1)
            lastFetched == null -> current.events
            else -> current.events.filter { it.timestampMs > lastFetched.timestampMs }
        }
        return fetched.copy(
            events = fetched.events + tail,
        )
    }

    fun prependTimeline(current: TimelineWindow, older: TimelineWindow): TimelineWindow {
        val existing = current.events.mapTo(HashSet(), SessionEvent::id)
        return current.copy(events = older.events.filterNot { it.id in existing } + current.events, hasOlder = older.hasOlder)
    }

    private fun <T> List<T>.upsert(item: T, idOf: (T) -> String): List<T> {
        val index = indexOfFirst { idOf(it) == idOf(item) }
        return if (index < 0) this + item else toMutableList().apply { set(index, item) }
    }

    private fun LoadedSessions.removeSession(id: String): LoadedSessions = if (id !in ids) this else copy(
        ids = ids - id,
        total = if (revision == 0L) (total - 1).coerceAtLeast(0) else total,
        nextOffset = if (revision == 0L) (nextOffset - 1).coerceAtLeast(0) else nextOffset,
    )
}

fun decodeTimelineWindow(
    result: JsonElement,
    sessionId: String,
    beforeId: String? = null,
    size: Int = TIMELINE_WINDOW_SIZE,
): TimelineWindow {
    require(size in 1..TIMELINE_WINDOW_SIZE)
    val array = (if (result is JsonObject) result["events"] else result) as? JsonArray
        ?: throw IllegalArgumentException("会话历史响应格式无效")
    if (result is JsonObject) {
        val hasOlder = result["has_older"]?.jsonPrimitive?.booleanOrNull
        val hasNewer = result["has_newer"]?.jsonPrimitive?.booleanOrNull
        if (hasOlder != null && hasNewer != null) {
            return TimelineWindow(sessionId, WireJson.decodeFromJsonElement(array), hasOlder, hasNewer)
        }
    }
    val end = if (beforeId == null) array.size else array.indexOfLast { it.jsonObject["id"]?.jsonPrimitive?.content == beforeId }
    require(end >= 0) { "会话历史已变更，请返回最新消息" }
    val start = (end - size).coerceAtLeast(0)
    val events = (start until end).map { WireJson.decodeFromJsonElement<SessionEvent>(array[it]) }
    return TimelineWindow(sessionId, events, hasOlder = start > 0, hasNewer = end < array.size)
}

/**
 * 候选连接的 hello 游标在发送时冻结，中继仍可继续前进。
 * 只有候选独立证明每一段连续，才可以把当前中继尚未处理的尾部应用一次。
 */
internal class LanCatchUp(private val stream: String?, since: Long, private val auth: AppFrame.Ok) {
    private var cursor = minOf(since, auth.latestSeq)

    init {
        require(auth.latestSeq >= 0 && !stream.isNullOrBlank() && auth.streamId == stream) { "事件流已变更，保留中继，重连时从快照恢复" }
        auth.missedEvents.forEach { advance(it) }
        require(cursor == auth.latestSeq) { "局域网重放不完整" }
    }

    suspend fun awaitPromotion(
        current: () -> EndpointState,
        receive: suspend () -> AppFrame,
    ): EndpointState? = withTimeoutOrNull(2_000) {
        var result = promote(current())
        while (result == null) {
            val event = receive() as? AppFrame.Event ?: continue
            if (!event.isLivePluginEvent) advance(event)
            result = promote(current())
        }
        result
    }

    private fun advance(event: AppFrame.Event) {
        require(event.seq == cursor + 1) { "局域网事件序号不连续" }
        cursor = event.seq
    }

    private fun promote(current: EndpointState): EndpointState? {
        val state = current.sessionState
        require(state.streamId == stream && current.phase == ConnectionPhase.CONNECTED)
        if (cursor < state.latestSeq) return null
        // 追平阶段每帧后立即判断，额外的实时帧只可能与中继重叠。
        val tail = auth.missedEvents.filter { it.seq > state.latestSeq }
        val merged = tail.fold(state, SessionReducer::apply)
        require(merged.latestSeq == cursor)
        return current.copy(
            authentication = current.authentication + 1,
            hostInfo = auth.hostInfo.copy(transport = LAN_TRANSPORT),
            rttMs = null,
            error = null,
            sessionState = merged.copy(pluginViews = emptyMap(), pendingSurfaces = emptyList()),
        )
    }
}
