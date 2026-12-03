package xyz.tether.mobile

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

const val TIMELINE_WINDOW_SIZE = 100
internal const val SESSION_PAGE_SIZE = 10

internal enum class SessionFilter(val wire: String, val label: String) {
    All("all", "全部"), Pending("pending", "待处理"), Running("running", "运行中");

    fun matches(session: Session, pendingIds: Set<String>): Boolean = when (this) {
        All -> true
        Pending -> session.id in pendingIds
        Running -> session.status == SessionStatus.Running
    }
}

data class SessionPageKey(val workspaceId: String, val filter: String)

data class LoadedSessions(val ids: List<String>, val total: Int, val nextOffset: Int, val hasMore: Boolean)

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
)

data class SessionState(
    val latestSeq: Long = 0,
    val workspaces: List<Workspace> = emptyList(),
    val workspaceGroups: List<WorkspaceGroup> = emptyList(),
    val sessions: Map<String, Session> = emptyMap(),
    val sessionTotal: Int? = null,
    val workspaceSessionTotals: Map<String, Int> = emptyMap(),
    val workspaceActivity: Map<String, WorkspaceActivity> = emptyMap(),
    val workspacePages: Map<SessionPageKey, LoadedSessions> = emptyMap(),
    val runners: List<RunnerInfo> = emptyList(),
    val accounts: List<RunnerAccountInfo> = emptyList(),
    val brains: List<BrainDescriptor> = emptyList(),
    val brainStatuses: List<BrainStatus> = emptyList(),
    val approvals: Map<String, PendingApproval> = emptyMap(),
    val questions: Map<String, PendingUserQuestion> = emptyMap(),
    val usages: Map<String, SessionUsage> = emptyMap(),
    val permissionMode: PermissionMode = PermissionMode.CliDefault,
    val timeline: TimelineWindow? = null,
) {
    val pendingSessionIds: Set<String> get() = approvals.keys + questions.keys
    val pendingCount: Int get() = approvals.size + questions.keys.count { it !in approvals }
    val totalSessions: Int get() = maxOf(sessionTotal ?: 0, sessions.size)

    fun workspaceTotal(id: String): Int = maxOf(workspaceSessionTotals[id] ?: 0, sessions.values.count { it.workspaceId == id })

    fun activity(id: String): WorkspaceActivity = workspaceActivity[id] ?: run {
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

    internal fun localSessionPage(workspaceId: String?, filter: SessionFilter, query: String?, offset: Int, limit: Int): SessionPage {
        val pending = pendingSessionIds
        val workspaceNames = workspaces.associate { it.id to it.name }
        val brainNames = brains.associate { it.id to it.displayName }
        val matches = sessions.values.asSequence().filter {
            (workspaceId == null || it.workspaceId == workspaceId) && filter.matches(it, pending) &&
                (query.isNullOrBlank() || listOfNotNull(it.title, it.runnerId, it.model, workspaceNames[it.workspaceId], brainNames[it.origin.brainId])
                    .any { field -> field.contains(query, ignoreCase = true) })
        }.sortedWith(drawerSessionOrder(pending)).toList()
        val entries = matches.drop(offset).take(limit)
        val next = offset + entries.size
        return SessionPage(entries, matches.size, offset, next, next < matches.size)
    }
}

object SessionReducer {
    fun replaceSnapshot(current: SessionState, snapshot: Snapshot, latestSeq: Long): SessionState {
        val sessions = snapshot.sessions.associateBy(Session::id)
        return SessionState(
            latestSeq = latestSeq,
            workspaces = snapshot.workspaces,
            workspaceGroups = snapshot.workspaceGroups,
            sessions = sessions,
            sessionTotal = snapshot.sessionTotal,
            workspaceSessionTotals = snapshot.workspaceSessionTotals,
            workspaceActivity = snapshot.workspaceActivity,
            runners = snapshot.runners,
            accounts = snapshot.accounts,
            brains = snapshot.brains,
            brainStatuses = snapshot.brainStatuses,
            approvals = snapshot.pendingApprovals.associateBy(PendingApproval::sessionId),
            questions = snapshot.pendingQuestions.associateBy(PendingUserQuestion::sessionId),
            usages = sessions.values.mapNotNull { session -> session.usage?.let { session.id to it } }.toMap() + snapshot.usages,
            permissionMode = snapshot.permissionMode,
            timeline = current.timeline?.takeIf { it.sessionId in sessions },
        )
    }

    fun authenticate(current: SessionState, auth: AppFrame.Ok, sinceSeq: Long): SessionState {
        if (sinceSeq <= 0 || current.latestSeq != sinceSeq || auth.latestSeq < sinceSeq) {
            return replaceSnapshot(current, auth.snapshot, auth.latestSeq)
        }
        var expected = sinceSeq
        val replay = auth.missedEvents
            .asSequence()
            .filter { it.seq > sinceSeq }
            .distinctBy(AppFrame.Event::seq)
            .sortedBy(AppFrame.Event::seq)
            .toList()
        if (!replay.all { it.seq == ++expected } || expected != auth.latestSeq) {
            return replaceSnapshot(current, auth.snapshot, auth.latestSeq)
        }
        val recovered = replay.fold(current, ::apply)
        val snapshot = auth.snapshot
        return recovered.copy(
            permissionMode = snapshot.permissionMode,
            sessionTotal = snapshot.sessionTotal,
            workspaceSessionTotals = snapshot.workspaceSessionTotals,
            workspaceActivity = snapshot.workspaceActivity,
            workspacePages = emptyMap(),
        )
    }

    fun mergeSessionPage(current: SessionState, page: SessionPage, key: SessionPageKey? = null): SessionState {
        val sessions = current.sessions.toMutableMap()
        val usages = current.usages.toMutableMap()
        for (session in page.sessions) {
            val existing = sessions[session.id]
            if (existing == null || session.updatedAtMs > existing.updatedAtMs) sessions[session.id] = session
            session.usage?.let { if (it.updatedAtMs >= (usages[session.id]?.updatedAtMs ?: 0)) usages[session.id] = it }
        }
        val merged = current.copy(sessions = sessions, usages = usages)
        if (key == null) return merged
        val previous = current.workspacePages[key]?.ids.orEmpty().takeIf { page.offset > 0 }.orEmpty()
        val loaded = LoadedSessions((previous + page.sessions.map(Session::id)).distinct(), page.total, page.nextOffset, page.hasMore)
        return merged.copy(
            workspacePages = current.workspacePages + (key to loaded),
            workspaceSessionTotals = if (key.filter == SessionFilter.All.wire) {
                current.workspaceSessionTotals + (key.workspaceId to page.total)
            } else current.workspaceSessionTotals,
        )
    }

    fun upsertLiveSession(current: SessionState, session: Session): SessionState {
        val usage = session.usage
        val workspace = session.workspaceId
        val total = current.workspaceSessionTotals[workspace]
        // Compact snapshots can omit old sessions. A later creation time identifies a new one.
        val created = session.id !in current.sessions && session.createdAtMs > current.activity(workspace).latestUpdatedAtMs
        return current.copy(
            sessions = current.sessions + (session.id to session),
            usages = if (usage != null && usage.updatedAtMs >= (current.usages[session.id]?.updatedAtMs ?: 0)) {
                current.usages + (session.id to usage)
            } else current.usages,
            sessionTotal = current.sessionTotal?.let { if (created) it + 1 else it },
            workspaceSessionTotals = if (total != null && created) current.workspaceSessionTotals + (workspace to total + 1)
            else current.workspaceSessionTotals,
        )
    }

    fun apply(current: SessionState, frame: AppFrame.Event): SessionState {
        if (frame.seq <= current.latestSeq) return current
        val next = when (val event = frame.payload) {
            is SessionUpdated -> upsertLiveSession(current, event.session)
            is SessionDeleted -> current.copy(
                sessions = current.sessions - event.sessionId,
                sessionTotal = current.sessionTotal?.let { (it - 1).coerceAtLeast(0) },
                workspaceSessionTotals = current.sessions[event.sessionId]?.workspaceId?.let { id ->
                    current.workspaceSessionTotals[id]?.let { current.workspaceSessionTotals + (id to (it - 1).coerceAtLeast(0)) }
                } ?: current.workspaceSessionTotals,
                workspacePages = current.workspacePages.mapValues { (_, page) ->
                    if (event.sessionId !in page.ids) page else page.copy(
                        ids = page.ids - event.sessionId,
                        total = (page.total - 1).coerceAtLeast(0),
                        nextOffset = (page.nextOffset - 1).coerceAtLeast(0),
                    )
                },
                approvals = current.approvals - event.sessionId,
                questions = current.questions - event.sessionId,
                usages = current.usages - event.sessionId,
                timeline = current.timeline?.takeUnless { it.sessionId == event.sessionId },
            )
            is SessionEventAppended -> {
                val timeline = current.timeline
                val entry = event.event
                if (timeline == null || timeline.sessionId != entry.sessionId || timeline.hasNewer ||
                    timeline.events.any { it.id == entry.id }
                ) {
                    current
                } else {
                    current.copy(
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
                    workspaceSessionTotals = current.workspaceSessionTotals.filterKeys { it in retained },
                    workspaceActivity = current.workspaceActivity.filterKeys { it in retained },
                    workspacePages = current.workspacePages.filterKeys { it.workspaceId in retained },
                    sessions = current.sessions - removedSessions,
                    approvals = current.approvals - removedSessions,
                    questions = current.questions - removedSessions,
                    usages = current.usages - removedSessions,
                    timeline = current.timeline?.takeUnless { it.sessionId in removedSessions },
                )
            }
            is ApprovalUpdated -> current.copy(
                approvals = if (event.approval == null) current.approvals - event.sessionId
                else current.approvals + (event.sessionId to event.approval),
            )
            is QuestionUpdated -> current.copy(
                questions = if (event.question == null) current.questions - event.sessionId
                else current.questions + (event.sessionId to event.question),
            )
            is BrainStatusChanged -> current.copy(brainStatuses = current.brainStatuses.upsert(event.status, BrainStatus::brainId))
            EventPayload.Ignored -> current
        }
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
