package xyz.tether.mobile

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

const val TIMELINE_WINDOW_SIZE = 100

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
}

object SessionReducer {
    fun replaceSnapshot(current: SessionState, snapshot: Snapshot, latestSeq: Long): SessionState {
        val sessions = snapshot.sessions.associateBy(Session::id)
        return SessionState(
            latestSeq = latestSeq,
            workspaces = snapshot.workspaces,
            workspaceGroups = snapshot.workspaceGroups,
            sessions = sessions,
            runners = snapshot.runners,
            accounts = snapshot.accounts,
            brains = snapshot.brains,
            brainStatuses = snapshot.brainStatuses,
            approvals = snapshot.pendingApprovals.associateBy(PendingApproval::sessionId),
            questions = snapshot.pendingQuestions.associateBy(PendingUserQuestion::sessionId),
            usages = snapshot.usages,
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
        return replay.fold(current, ::apply).copy(permissionMode = auth.snapshot.permissionMode)
    }

    fun apply(current: SessionState, frame: AppFrame.Event): SessionState {
        if (frame.seq <= current.latestSeq) return current
        val next = when (val event = frame.payload) {
            is SessionUpdated -> current.copy(sessions = current.sessions + (event.session.id to event.session))
            is SessionDeleted -> current.copy(
                sessions = current.sessions - event.sessionId,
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
                            events = (timeline.events + entry).takeLast(TIMELINE_WINDOW_SIZE),
                            hasOlder = timeline.hasOlder || timeline.events.size >= TIMELINE_WINDOW_SIZE,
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
        return next.copy(latestSeq = frame.seq)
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
        val merged = fetched.events + tail
        return fetched.copy(
            events = merged.takeLast(TIMELINE_WINDOW_SIZE),
            hasOlder = fetched.hasOlder || merged.size > TIMELINE_WINDOW_SIZE,
        )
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
    val end = if (beforeId == null) array.size else array.indexOfLast { it.jsonObject["id"]?.jsonPrimitive?.content == beforeId }
    require(end >= 0) { "会话历史已变更，请返回最新消息" }
    val start = (end - size).coerceAtLeast(0)
    val events = (start until end).map { index ->
        WireJson.decodeFromJsonElement(SessionEvent.serializer(), array[index])
    }
    return TimelineWindow(sessionId, events, hasOlder = start > 0, hasNewer = end < array.size)
}
