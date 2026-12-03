package xyz.tether.mobile

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri

internal data class SessionTarget(val hostKey: String, val sessionId: String)

internal enum class NoticeKind(val label: String) {
    Approval("审批待确认"),
    Question("有问题待回答"),
    Completed("会话已完成"),
    Failed("会话执行失败"),
    Cancelled("会话已取消"),
}

internal data class SessionNotice(val sessionId: String, val kind: NoticeKind)

internal fun AppFrame.Event.sessionNotice(state: SessionState): SessionNotice? = when (val payload = payload) {
    is ApprovalUpdated -> payload.approval?.takeIf {
        state.approvals[payload.sessionId]?.approvalId == it.approvalId
    }?.let { SessionNotice(payload.sessionId, NoticeKind.Approval) }
    is QuestionUpdated -> payload.question?.takeIf {
        state.questions[payload.sessionId]?.questionId == it.questionId
    }?.let { SessionNotice(payload.sessionId, NoticeKind.Question) }
    is SessionEventAppended -> when (payload.event.kind) {
        is SessionEventKind.Completed -> SessionNotice(payload.event.sessionId, NoticeKind.Completed)
        is SessionEventKind.Failed -> SessionNotice(payload.event.sessionId, NoticeKind.Failed)
        SessionEventKind.Cancelled -> SessionNotice(payload.event.sessionId, NoticeKind.Cancelled)
        else -> null
    }
    else -> null
}

internal class SessionNotifications(private val context: Context) {
    private val manager = context.getSystemService(NotificationManager::class.java)

    init {
        manager.createNotificationChannel(NotificationChannel(CHANNEL, "会话通知", NotificationManager.IMPORTANCE_DEFAULT))
    }

    fun available(): Boolean = manager.areNotificationsEnabled() &&
        manager.getNotificationChannel(CHANNEL)?.importance != NotificationManager.IMPORTANCE_NONE

    fun clear() = manager.cancelAll()

    fun onEvent(connection: EndpointState, frame: AppFrame.Event) {
        val hostKey = connection.hostKey ?: return
        if (frame.event !in NOTICE_EVENTS) return
        val state = connection.sessionState
        val notice = frame.sessionNotice(state)
        if (notice == null) {
            when (val payload = frame.payload) {
                is ApprovalUpdated -> if (payload.sessionId !in state.approvals) {
                    manager.cancel(tag(hostKey, payload.sessionId, NoticeKind.Approval), 0)
                }
                is QuestionUpdated -> if (payload.sessionId !in state.questions) {
                    manager.cancel(tag(hostKey, payload.sessionId, NoticeKind.Question), 0)
                }
                else -> Unit
            }
            return
        }
        if (!available()) return
        val sessionTitle = state.sessions[notice.sessionId]?.title?.takeIf(String::isNotBlank) ?: "Tether 会话"
        val target = Intent(context, MainActivity::class.java).setAction(OPEN_SESSION)
            .setData(Uri.Builder().scheme("tether").authority("session")
                .appendQueryParameter("host", hostKey).appendQueryParameter("id", notice.sessionId).build())
            .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        val click = PendingIntent.getActivity(context, 0, target, PendingIntent.FLAG_IMMUTABLE)
        val notification = Notification.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_tether_notice)
            .setContentTitle(notice.kind.label)
            .setContentText(sessionTitle)
            .setSubText(connection.hostInfo?.hostName)
            .setContentIntent(click)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setAutoCancel(true)
            .build()
        manager.notify(tag(hostKey, notice.sessionId, notice.kind), 0, notification)
    }

    private fun tag(hostKey: String, sessionId: String, kind: NoticeKind) = "$hostKey/$sessionId/${kind.name}"

    companion object {
        const val CHANNEL = "tether-sessions"
        const val OPEN_SESSION = "xyz.tether.mobile.OPEN_SESSION"
        private val NOTICE_EVENTS = setOf("core.session_event", "core.approval_updated", "core.question_updated")
    }
}
