@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
package xyz.tether.mobile

import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.unit.dp

internal data class InboxFilter(val status: String? = null, val workspace: String? = null, val source: String? = null) {
    fun accepts(session: Session?) = (workspace == null || workspace == session?.workspaceId) &&
        (source == null || source == session?.origin?.label)
}

private val SessionOrigin.label get() = botId ?: if (type == "local") "本地" else type
private val inboxSections = listOf("待审批", "待回答", "运行中", "刚完成")

@Composable
internal fun InboxDrawer(state: SessionState, filter: InboxFilter, change: (InboxFilter) -> Unit, clear: () -> Unit) {
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp)) {
        @Composable fun section(title: String, options: Map<String,String>, selected: String?, select: (String?) -> Unit) {
            Text(title, style = MaterialTheme.typography.titleMedium)
            options.forEach { (id, label) ->
                TextButton({ select(id.takeUnless { it == selected }) }) { Text(if (id == selected) "✓  $label" else label) }
            }
        }
        section("状态", inboxSections.associateWith { it }, filter.status) { change(filter.copy(status = it)) }
        section("工作区", state.workspaces.associate { it.id to it.name }, filter.workspace) { change(filter.copy(workspace = it)) }
        section("来源", state.sessions.values.map { it.origin.label }.associateWith { it }, filter.source) { change(filter.copy(source = it)) }
        TextButton(clear) { Text("清除已完成提醒") }
    }
}

@Composable
internal fun InboxScreen(
    connection: EndpointState, endpoint: SessionEndpoint, store: ConversationStore, filter: InboxFilter,
    reset: () -> Unit, menu: () -> Unit, open: (String) -> Unit,
) {
    val host = connection.hostKey ?: return
    val state = connection.sessionState
    val pending = state.pendingSessionIds.filter { filter.accepts(state.sessions[it]) }
    val running = state.sessions.values.filter {
        it.status == SessionStatus.Running && filter.accepts(it) && (filter.status != null || it.id !in state.pendingSessionIds)
    }
    val completed = state.recentCompletions.filter { filter.accepts(state.sessions[it.sessionId]) }
    Column(Modifier.fillMaxSize()) {
        ConversationHeader("待办", menu, state.pendingCount)
        if (filter != InboxFilter()) TextButton(reset) {
            Text(listOfNotNull(filter.status, state.workspaces.find { it.id == filter.workspace }?.name, filter.source)
                .joinToString(" · ") + "  ×")
        }
        LazyColumn(Modifier.weight(1f), contentPadding = PaddingValues(14.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            var empty = true
            for ((index, title) in inboxSections.withIndex()) {
                if (filter.status != null && filter.status != title) continue
                val ids = when (index) {
                    0 -> pending.filter { it in state.approvals }
                    1 -> pending.filter { it in state.questions }
                    2 -> running.map { it.id }
                    else -> completed.map { it.sessionId }
                }
                if (ids.isEmpty()) continue
                empty = false
                item { Text(title, style = MaterialTheme.typography.titleMedium) }
                items(ids.size, key = { "$title:${if (index == 3) completed[it].eventId else ids[it]}" }) { i ->
                    val id = ids[i]
                    val ui = store.session(host, id)
                    TetherCard {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text(state.sessions[id]?.title ?: "会话", Modifier.weight(1f), maxLines = 2)
                            TextButton({ open(id) }) { Text("跳转") }
                        }
                        when (index) {
                            0, 1 -> PendingControls(ui, connection, endpoint, id, approvalVisible = index == 0,
                                questionVisible = index == 1, swipe = index == 0)
                            2 -> Row(verticalAlignment = Alignment.CenterVertically) {
                                val pulse by rememberInfiniteTransition(label = "运行").animateFloat(.45f, 1f,
                                    infiniteRepeatable(tween(900), RepeatMode.Reverse), label = "进度")
                                LinearProgressIndicator(Modifier.weight(1f).alpha(pulse))
                                TextButton({ ui.stop(endpoint, id) }, enabled = !ui.stopping &&
                                    connection.phase == ConnectionPhase.CONNECTED) { Text("停止") }
                            }
                            else -> {
                                val event = completed[i]
                                Text(event.summary)
                                Text("${event.changedFilesCount} 个文件 · ${relativeSessionTime(event.timestampMs, System.currentTimeMillis())}",
                                    style = MaterialTheme.typography.labelSmall, color = TetherPalette.textSecondary)
                            }
                        }
                        ui.failure?.let { Text(it, color = TetherPalette.errorText) }
                    }
                }
            }
            if (empty) item { Text("暂无待办", color = TetherPalette.textSecondary) }
        }
    }
}
