@file:OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
package xyz.tether.mobile

import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

internal data class InboxFilter(val status: String? = null, val workspace: String? = null, val source: String? = null) {
    fun accepts(session: Session?) = (workspace == null || workspace == session?.workspaceId) &&
        (source == null || source == session?.origin?.label)
}

private val SessionOrigin.label get() = botId ?: if (type == "local") "本地" else type
private val inboxSections = listOf("待审批", "待回答", "运行中", "刚完成")

@Composable
internal fun InboxDrawer(state: SessionState, filter: InboxFilter, change: (InboxFilter) -> Unit, clear: () -> Unit) {
    val palette = TetherPalette
    @Composable
    fun section(title: String, all: String, options: Map<String, String>, selected: String?, select: (String?) -> Unit) {
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(title, Modifier.padding(start = 4.dp), style = MaterialTheme.typography.labelMedium,
                color = palette.textSecondary)
            FlowRow(Modifier.fillMaxWidth().selectableGroup(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp)) {
                TetherFilterChip(selected == null, all, { select(null) })
                options.forEach { (id, label) ->
                    TetherFilterChip(selected == id, label, { select(id.takeUnless { it == selected }) })
                }
            }
        }
    }
    Column(Modifier.fillMaxSize().padding(horizontal = 16.dp).padding(top = 12.dp, bottom = 10.dp)) {
        Text("待办筛选与工作区范围", Modifier.padding(start = 4.dp, top = 6.dp, bottom = 20.dp),
            color = palette.textPrimary, style = MaterialTheme.typography.titleLarge)
        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(30.dp)) {
            section("状态", "全部待办", inboxSections.associateWith { it }, filter.status) {
                change(filter.copy(status = it))
            }
            section("工作区", "全部", state.workspaces.associate { it.id to it.name }, filter.workspace) {
                change(filter.copy(workspace = it))
            }
            val sources = state.sessions.values.map { it.origin.label }.associateWith { if (it == "mobile") "手机" else it }
            section("来源", "全部", sources, filter.source) { change(filter.copy(source = it)) }
        }
        Row(Modifier.padding(top = 10.dp).fillMaxWidth().clip(RoundedCornerShape(16.dp))
            .background(palette.insetBg).clickable(role = Role.Button, onClick = clear).heightIn(min = 46.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterHorizontally),
            verticalAlignment = Alignment.CenterVertically) {
            PluginIcon("circle-check", palette.button, Modifier.size(18.dp))
            Text("清除已完成通知", style = MaterialTheme.typography.labelLarge, color = palette.textSecondary)
        }
    }
}

@Composable
internal fun InboxScreen(
    connection: EndpointState, endpoint: SessionEndpoint, store: ConversationStore, filter: InboxFilter,
    reset: () -> Unit, menu: () -> Unit, open: (String) -> Unit,
) {
    val host = connection.hostKey ?: return
    val state = connection.sessionState
    val palette = TetherPalette
    val workspaces = state.workspaces.associate { it.id to it.name }
    val pendingIds = state.pendingSessionIds
    val pending = pendingIds.filter { id ->
        filter.accepts(state.sessions[id]) && when (filter.status) {
            null -> true
            "待审批" -> id in state.approvals
            "待回答" -> id in state.questions
            else -> false
        }
    }.sortedByDescending { it in state.approvals }
    val running = state.sessions.values.filter {
        it.status == SessionStatus.Running && filter.accepts(it) &&
            (filter.status == "运行中" || (filter.status == null && it.id !in pendingIds))
    }
    val completed = state.recentCompletions.filter {
        (filter.status == null || filter.status == "刚完成") && filter.accepts(state.sessions[it.sessionId])
    }
    val filtered = filter != InboxFilter()
    @Composable
    fun heading(title: String, count: Int) {
        Row(Modifier.padding(top = 8.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(title, style = MaterialTheme.typography.titleMedium, color = palette.textPrimary)
            Text(count.toString(), Modifier.background(palette.insetBg, CircleShape).padding(8.dp, 2.dp),
                style = MaterialTheme.typography.labelMedium, color = palette.textSecondary)
        }
    }
    Column(Modifier.fillMaxSize()) {
        ConversationHeader("待办", menu, state.pendingCount)
        if (filtered) {
            val summary = listOfNotNull(filter.status, filter.workspace?.let { workspaces[it] ?: "工作区" },
                filter.source?.let { if (it == "mobile") "手机" else it }).joinToString(" · ")
            Row(Modifier.padding(horizontal = 18.dp).clip(CircleShape).background(palette.button)
                .clickable(role = Role.Button, onClickLabel = "清除筛选", onClick = reset).padding(12.dp, 7.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(summary, Modifier.weight(1f, fill = false), style = MaterialTheme.typography.labelMedium,
                    color = palette.accentFg, maxLines = 1, overflow = TextOverflow.Ellipsis)
                PluginIcon("x", palette.accentFg, Modifier.size(15.dp))
            }
        }
        LazyColumn(
            Modifier.weight(1f).fillMaxWidth(),
            contentPadding = PaddingValues(start = 18.dp, top = 12.dp, end = 18.dp,
                bottom = 12.dp + LocalFloatingDockInset.current),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (pending.isNotEmpty()) item { heading("需要你处理", pending.size) }
            items(pending, key = { "pending:$it" }) { id ->
                val session = state.sessions[id]
                val ui = store.session(host, id)
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    PendingControls(ui, connection, endpoint, id, approvalVisible = filter.status != "待回答",
                        questionVisible = filter.status != "待审批", swipe = true, sessionLink = {
                            Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).clickable { open(id) }
                                .heightIn(min = 38.dp), verticalAlignment = Alignment.CenterVertically) {
                                Text(listOfNotNull(workspaces[session?.workspaceId], session?.title ?: "进入会话")
                                    .joinToString(" · "), Modifier.weight(1f), maxLines = 2, overflow = TextOverflow.Ellipsis,
                                    color = palette.textSecondary, style = MaterialTheme.typography.bodySmall)
                                PluginIcon("chevron-right", palette.textSecondary, Modifier.size(16.dp))
                            }
                        })
                    ui.failure?.let { Text(it, color = palette.errorText) }
                }
            }
            if (running.isNotEmpty()) item { heading("运行中", running.size) }
            items(running, key = { "running:${it.id}" }) { session ->
                val ui = store.session(host, session.id)
                TetherCard(onClick = { open(session.id) }) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(workspaces[session.workspaceId] ?: session.workspaceId, color = palette.textSecondary,
                                style = MaterialTheme.typography.labelSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            Text(session.title.ifBlank { "未命名会话" }, style = MaterialTheme.typography.titleSmall,
                                color = palette.textPrimary, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        }
                        ActionPill("停止", icon = "square", background = palette.errorSoft, foreground = palette.errorText,
                            enabled = !ui.stopping && connection.phase == ConnectionPhase.CONNECTED) {
                            ui.stop(endpoint, session.id)
                        }
                    }
                    Spacer(Modifier.height(12.dp))
                    val pulse = rememberInfiniteTransition(label = "运行").animateFloat(.58f, 1f,
                        infiniteRepeatable(tween(950), RepeatMode.Reverse), label = "进度")
                    Box(Modifier.fillMaxWidth().height(6.dp).clip(CircleShape).background(palette.insetBg)) {
                        LinearProgressIndicator(Modifier.fillMaxSize().graphicsLayer { alpha = pulse.value },
                            color = palette.mint, trackColor = palette.insetBg)
                    }
                    ui.failure?.let { Text(it, color = palette.errorText) }
                }
            }
            if (completed.isNotEmpty()) item { heading("刚完成", completed.size) }
            items(completed, key = { "done:${it.eventId}" }) { event ->
                TetherCard(onClick = { open(event.sessionId) }) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        Box(Modifier.size(30.dp).background(palette.okSoft, CircleShape), contentAlignment = Alignment.Center) {
                            PluginIcon("check", palette.statusOk, Modifier.size(17.dp))
                        }
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                            val title = state.sessions[event.sessionId]?.title?.takeIf(String::isNotBlank)
                            Text(title ?: event.summary.ifBlank { "会话已完成" }, style = MaterialTheme.typography.titleSmall,
                                maxLines = 1, overflow = TextOverflow.Ellipsis)
                            if (title != null && event.summary.isNotBlank() && event.summary != title)
                                Text(event.summary, style = MaterialTheme.typography.bodySmall, color = palette.textSecondary,
                                    maxLines = 2, overflow = TextOverflow.Ellipsis)
                            Text("${event.changedFilesCount} 个文件变更 · ${relativeSessionTime(event.timestampMs, System.currentTimeMillis())}",
                                style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
                        }
                        PluginIcon("chevron-right", palette.textSecondary, Modifier.size(16.dp))
                    }
                }
            }
            if (pending.isEmpty() && running.isEmpty() && completed.isEmpty()) item {
                Column(Modifier.fillParentMaxSize().padding(16.dp), horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center) {
                    Box(Modifier.size(64.dp).background(palette.insetBg, CircleShape), contentAlignment = Alignment.Center) {
                        PluginIcon(if (filtered) "search" else "circle-check", palette.button, Modifier.size(30.dp))
                    }
                    Text(if (filtered) "没有匹配的待办" else "暂无待办", Modifier.padding(top = 16.dp),
                        style = MaterialTheme.typography.titleMedium)
                    Text(if (filtered) "清除筛选或换一个工作区试试" else "新的审批、问题和运行进度会显示在这里",
                        Modifier.padding(top = 6.dp), color = palette.textSecondary, textAlign = TextAlign.Center,
                        style = MaterialTheme.typography.bodySmall)
                }
            }
        }
    }
}
