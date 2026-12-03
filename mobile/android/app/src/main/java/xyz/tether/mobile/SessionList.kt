package xyz.tether.mobile

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.delay

private enum class SessionFilter(val label: String) {
    All("全部"), Pending("待回复"), Running("运行中"),
}

internal enum class TetherTab(val label: String) {
    Sessions("会话"), Host("主机"), Settings("设置"),
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun SessionList(
    connection: EndpointState,
    onSelectHost: () -> Unit,
    onNewSession: () -> Unit,
    onOpenSession: (String) -> Unit,
    onRetry: (() -> Unit)? = null,
) {
    val palette = TetherPalette
    val state = connection.sessionState
    val connected = connection.phase == ConnectionPhase.CONNECTED
    val connecting = connection.phase in setOf(
        ConnectionPhase.CONNECTING, ConnectionPhase.AUTHENTICATING, ConnectionPhase.RECONNECTING,
    )
    var query by rememberSaveable(connection.hostKey) { mutableStateOf("") }
    var searching by rememberSaveable(connection.hostKey) { mutableStateOf(false) }
    var filter by rememberSaveable(connection.hostKey) { mutableStateOf(SessionFilter.All) }
    val searchFocus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(Unit) {
        while (true) {
            delay(60_000)
            now = System.currentTimeMillis()
        }
    }
    LaunchedEffect(searching) {
        if (searching) {
            searchFocus.requestFocus()
            keyboard?.show()
        }
    }
    BackHandler(searching) {
        searching = false
        query = ""
    }
    val workspaces = remember(state.workspaces) { state.workspaces.associateBy(Workspace::id) }
    val brains = remember(state.brains, state.brainStatuses) {
        state.brainStatuses.associate { it.brainId to it.displayName } +
            state.brains.associate { it.id to it.displayName }
    }
    val runners = remember(state.runners) { state.runners.associate { it.id to it.displayName } }
    val pendingIds = remember(state.approvals, state.questions) { state.pendingSessionIds }
    val matches = remember(state.sessions, workspaces, brains, runners, query) {
        val needle = query.trim()
        state.sessions.values.filter { session ->
            needle.isEmpty() || listOfNotNull(
                session.title, session.runnerId, session.model, runners[session.runnerId],
                session.origin.brainId?.let { id -> if (id == "mobile") "手机" else brains[id] ?: id },
                workspaces[session.workspaceId]?.name,
            ).any { it.contains(needle, ignoreCase = true) }
        }
    }
    val pendingCount = remember(matches, pendingIds) { matches.count { it.id in pendingIds } }
    val runningIds = remember(matches, pendingIds) {
        matches.asSequence().filter { it.status == SessionStatus.Running && it.id !in pendingIds }
            .map(Session::id).toSet()
    }
    val groups = remember(matches, pendingIds, runningIds, workspaces, filter) {
        matches
            .filter {
                when (filter) {
                    SessionFilter.All -> true
                    SessionFilter.Pending -> it.id in pendingIds
                    SessionFilter.Running -> it.id in runningIds
                }
            }
            .sortedWith(
                compareByDescending<Session> { it.id in pendingIds }
                    .thenByDescending(Session::displayTimestamp),
            )
            .groupBy(Session::workspaceId)
            .entries.sortedBy { workspaces[it.key]?.sortOrder ?: Long.MAX_VALUE }
    }
    val hostStatus = when (connection.phase) {
        ConnectionPhase.DISCONNECTED -> if (connection.hostKey == null) "选择主机" else "已断开"
        ConnectionPhase.CONNECTING -> "连接中"
        ConnectionPhase.HOST_OFFLINE -> "离线"
        ConnectionPhase.AUTHENTICATING -> "验证中"
        ConnectionPhase.CONNECTED -> connection.rttMs?.let { "$it ms" } ?: "在线"
        ConnectionPhase.RECONNECTING -> "重连中"
        ConnectionPhase.ERROR -> "连接失败"
    }
    Column(Modifier.fillMaxSize()) {
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Box(
                Modifier.weight(1f).heightIn(min = 48.dp),
                contentAlignment = Alignment.CenterStart,
            ) {
                Box(
                    Modifier.widthIn(max = 280.dp).clip(CircleShape).clickable(
                        role = Role.Button, onClickLabel = "切换主机", onClick = onSelectHost,
                    ).heightIn(min = 48.dp),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    Row(
                        Modifier.background(palette.insetBg, CircleShape)
                            .border(1.dp, palette.hairline, CircleShape)
                            .padding(horizontal = 11.dp, vertical = 5.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(7.dp),
                    ) {
                        val dot = when {
                            connected -> palette.statusOk
                            connecting -> palette.accent
                            else -> palette.textSecondary
                        }
                        StatusDot(dot)
                        val hostName = connection.hostInfo?.hostName
                        if (hostName != null) {
                            Text(
                                hostName, Modifier.weight(1f, fill = false),
                                style = MaterialTheme.typography.labelMedium,
                                maxLines = 1, overflow = TextOverflow.Ellipsis,
                            )
                        }
                        Text(
                            hostStatus,
                            style = MaterialTheme.typography.labelSmall,
                            color = palette.textSecondary,
                            maxLines = 1,
                        )
                        Icon(Icons.Filled.KeyboardArrowDown, null, Modifier.size(14.dp), tint = palette.textSecondary)
                    }
                }
            }
            IconButton(
                onClick = {
                    searching = !searching
                    if (!searching) query = ""
                },
                enabled = connection.hostKey != null,
            ) {
                Box(
                    Modifier.size(34.dp).background(palette.insetBg, MaterialTheme.shapes.small)
                        .border(1.dp, palette.hairline, MaterialTheme.shapes.small),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        if (searching) Icons.Filled.Close else Icons.Filled.Search,
                        if (searching) "关闭搜索" else "搜索会话",
                        Modifier.size(18.dp),
                    )
                }
            }
            IconButton(onClick = onNewSession, enabled = connected) {
                Box(
                    Modifier.size(34.dp).background(
                        if (connected) palette.accent else palette.insetBg,
                        MaterialTheme.shapes.small,
                    ),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        Icons.Filled.Add, "新建会话", Modifier.size(20.dp),
                        tint = if (connected) palette.accentFg else palette.textSecondary,
                    )
                }
            }
        }
        if (searching) {
            OutlinedTextField(
                value = query,
                onValueChange = { query = it },
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp).focusRequester(searchFocus),
                singleLine = true,
                label = { Text("搜索会话") },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),
            )
        }
        FlowRow(
            Modifier.fillMaxWidth().padding(horizontal = 16.dp).selectableGroup(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            for (option in SessionFilter.entries) {
                val selected = filter == option
                val count = when (option) {
                    SessionFilter.All -> matches.size
                    SessionFilter.Pending -> pendingCount
                    SessionFilter.Running -> runningIds.size
                }
                Box(
                    Modifier.clip(CircleShape).selectable(selected, role = Role.Tab) { filter = option }
                        .heightIn(min = 48.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Row(
                        Modifier.background(
                            if (selected) palette.accent.copy(alpha = 0.15f) else palette.insetBg,
                            CircleShape,
                        ).border(
                            1.dp, if (selected) palette.accent.copy(alpha = 0.55f) else palette.hairline,
                            CircleShape,
                        ).padding(horizontal = 11.dp, vertical = 5.dp),
                        horizontalArrangement = Arrangement.spacedBy(5.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        when (option) {
                            SessionFilter.Pending -> StatusDot(palette.statusWarn, Modifier.size(6.dp))
                            SessionFilter.Running -> StatusDot(palette.statusOk, Modifier.size(6.dp))
                            SessionFilter.All -> Unit
                        }
                        Text(
                            "${option.label} $count", style = MaterialTheme.typography.labelMedium,
                            color = if (selected) palette.accent else palette.textPrimary,
                        )
                    }
                }
            }
        }
        if (connecting) {
            LinearProgressIndicator(Modifier.fillMaxWidth().padding(horizontal = 16.dp))
        }
        connection.error?.let { detail ->
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp)
                    .background(palette.insetBg, MaterialTheme.shapes.medium).padding(start = 12.dp, end = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    detail, Modifier.weight(1f).padding(vertical = 10.dp),
                    style = MaterialTheme.typography.bodySmall, color = palette.textPrimary,
                )
                if (connection.phase == ConnectionPhase.ERROR && onRetry != null) {
                    TextButton(onClick = onRetry) { Text("重试") }
                }
            }
        }
        LazyColumn(
            modifier = Modifier.weight(1f).fillMaxWidth(),
            contentPadding = PaddingValues(start = 16.dp, top = 2.dp, end = 16.dp, bottom = 16.dp),
        ) {
            if (groups.isEmpty() && !connecting) {
                item {
                    val message = when {
                        connection.hostKey == null -> "选择主机以查看会话"
                        !connected && matches.isEmpty() && query.isBlank() -> "连接主机后可查看会话"
                        query.isNotBlank() -> "没有匹配的会话"
                        filter == SessionFilter.Pending -> "暂无待回复的会话"
                        filter == SessionFilter.Running -> "暂无运行中的会话"
                        else -> "暂无会话"
                    }
                    Text(
                        message, Modifier.fillMaxWidth().padding(vertical = 32.dp),
                        textAlign = TextAlign.Center, style = MaterialTheme.typography.bodyMedium,
                        color = palette.textSecondary,
                    )
                }
            }
            for ((workspaceId, sessions) in groups) {
                item(key = "workspace:$workspaceId", contentType = "workspace") {
                    Row(
                        Modifier.fillMaxWidth().padding(start = 4.dp, end = 4.dp, top = 12.dp, bottom = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        ListGlyph(ListIcon.Folder, palette.textSecondary)
                        Text(
                            workspaces[workspaceId]?.name ?: "未知工作区",
                            Modifier.weight(1f), style = MaterialTheme.typography.labelMedium,
                            color = palette.textSecondary, maxLines = 1, overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            "${sessions.size} 个会话", style = MaterialTheme.typography.labelSmall,
                            color = palette.textSecondary,
                        )
                    }
                }
                itemsIndexed(sessions, key = { _, session -> "session:${session.id}" }, contentType = { _, _ -> "session" }) {
                    index, session ->
                    val brainId = session.origin.brainId
                    val source = when (brainId) {
                        null -> "本地 · ${session.runnerId}"
                        "mobile" -> "手机 → ${session.runnerId}"
                        else -> "${brains[brainId] ?: brainId} → ${session.runnerId}"
                    }
                    SessionListRow(
                        session = session,
                        meta = session.model?.let { "$source · $it" } ?: source,
                        approval = state.approvals[session.id],
                        question = state.questions[session.id],
                        now = now,
                        first = index == 0,
                        last = index == sessions.lastIndex,
                        onClick = { onOpenSession(session.id) },
                    )
                }
            }
        }
    }
}

@Composable
private fun SessionListRow(
    session: Session,
    meta: String,
    approval: PendingApproval?,
    question: PendingUserQuestion?,
    now: Long,
    first: Boolean,
    last: Boolean,
    onClick: () -> Unit,
) {
    val palette = TetherPalette
    val radius = 12.dp
    val shape = RoundedCornerShape(
        topStart = if (first) radius else 0.dp, topEnd = if (first) radius else 0.dp,
        bottomStart = if (last) radius else 0.dp, bottomEnd = if (last) radius else 0.dp,
    )
    val innerShape = RoundedCornerShape(
        topStart = if (first) 11.dp else 0.dp, topEnd = if (first) 11.dp else 0.dp,
        bottomStart = if (last) 11.dp else 0.dp, bottomEnd = if (last) 11.dp else 0.dp,
    )
    val preview = approval?.detail?.takeIf(String::isNotBlank) ?: approval?.title
        ?: question?.message?.takeIf(String::isNotBlank) ?: question?.questions?.firstOrNull()?.prompt
    val timestamp = session.displayTimestamp
    val updated = if (timestamp > 0) relativeSessionTime(timestamp, now) else null
    Column(
        Modifier.fillMaxWidth().clip(shape).background(palette.hairline)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(start = 1.dp, end = 1.dp, top = if (first) 1.dp else 0.dp, bottom = 1.dp)
            .background(palette.surfaceBg, innerShape).padding(horizontal = 13.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(
            Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(7.dp),
        ) {
            StatusDot(RunnerColor(session.runnerId))
            Text(
                session.title.ifBlank { "未命名会话" }, Modifier.weight(1f),
                style = MaterialTheme.typography.titleSmall,
                color = palette.textPrimary, maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
            if (session.unread) {
                StatusDot(palette.accent, Modifier.semantics { stateDescription = "未读" })
            }
            if (updated != null) {
                Text(updated, style = MaterialTheme.typography.labelSmall, color = palette.textSecondary, maxLines = 1)
            }
        }
        Row(
            Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                meta, Modifier.weight(1f), style = MaterialTheme.typography.bodySmall,
                color = palette.textSecondary, maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
            when {
                approval != null -> StatusPill("待确认", palette.statusWarn)
                question != null -> StatusPill("待回答", palette.statusWarn)
                session.status == SessionStatus.Running -> StatusPill("运行中", palette.statusOk)
                session.status == SessionStatus.Failed -> StatusPill("失败", palette.statusErr)
            }
        }
        if (!preview.isNullOrBlank()) {
            Row(
                Modifier.fillMaxWidth().background(palette.insetBg, MaterialTheme.shapes.extraSmall)
                    .padding(horizontal = 8.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp),
            ) {
                if (approval != null) Icon(Icons.Filled.Lock, null, Modifier.size(12.dp), tint = palette.textSecondary)
                Text(
                    preview, style = MaterialTheme.typography.labelSmall,
                    fontFamily = if (approval != null) FontFamily.Monospace else null,
                    color = palette.textSecondary, maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

private val Session.displayTimestamp: Long get() = maxOf(createdAtMs, updatedAtMs, lastAttentionAtMs ?: 0L)
private val sessionDateFormat = DateTimeFormatter.ofPattern("M月d日")

private fun relativeSessionTime(timestamp: Long, now: Long): String {
    val minutes = ((now - timestamp) / 60_000).coerceAtLeast(0)
    if (minutes < 1) return "刚刚"
    if (minutes < 60) return "${minutes}m"
    val zone = ZoneId.systemDefault()
    val today = Instant.ofEpochMilli(now).atZone(zone).toLocalDate()
    val date = Instant.ofEpochMilli(timestamp).atZone(zone).toLocalDate()
    return when {
        date >= today -> "${minutes / 60}h"
        date == today.minusDays(1) -> "昨天"
        else -> sessionDateFormat.format(date)
    }
}

@Composable
internal fun TetherBottomBar(
    selected: TetherTab,
    onSelect: (TetherTab) -> Unit,
    pendingCount: Int = 0,
    hostOnline: Boolean = false,
) {
    val palette = TetherPalette
    Column(Modifier.fillMaxWidth().background(palette.railBg).navigationBarsPadding()) {
        HorizontalDivider(color = palette.hairline)
        Row(Modifier.fillMaxWidth().selectableGroup()) {
            for (tab in TetherTab.entries) {
                val active = selected == tab
                val tint = if (active) palette.accent else palette.textSecondary
                Column(
                    Modifier.weight(1f).heightIn(min = 62.dp).selectable(
                        selected = active, role = Role.Tab, onClick = { onSelect(tab) },
                    ).semantics {
                        when {
                            tab == TetherTab.Sessions && pendingCount > 0 -> stateDescription = "$pendingCount 个会话待回复"
                            tab == TetherTab.Host && hostOnline -> stateDescription = "主机在线"
                        }
                    }.padding(vertical = 6.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(3.dp, Alignment.CenterVertically),
                ) {
                    Box(
                        Modifier.size(width = 61.dp, height = 30.dp)
                            .background(if (active) palette.accent.copy(alpha = 0.15f) else Color.Transparent, CircleShape),
                        contentAlignment = Alignment.Center,
                    ) {
                        when (tab) {
                            TetherTab.Sessions -> {
                                ListGlyph(ListIcon.Terminal, tint)
                                if (pendingCount > 0) {
                                    Box(
                                        Modifier.align(Alignment.TopEnd).padding(end = 4.dp)
                                            .widthIn(min = 16.dp).heightIn(min = 16.dp)
                                            .background(palette.statusWarn, CircleShape).padding(horizontal = 3.dp),
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        Text(
                                            if (pendingCount > 99) "99+" else pendingCount.toString(),
                                            Modifier.clearAndSetSemantics {},
                                            style = MaterialTheme.typography.labelSmall,
                                            color = if (palette.dark) palette.canvasBg else palette.textPrimary,
                                        )
                                    }
                                }
                            }
                            TetherTab.Host -> {
                                ListGlyph(ListIcon.Host, tint)
                                if (hostOnline) {
                                    StatusDot(palette.statusOk, Modifier.align(Alignment.TopEnd).padding(top = 4.dp, end = 8.dp))
                                }
                            }
                            TetherTab.Settings -> Icon(Icons.Filled.Settings, null, Modifier.size(18.dp), tint = tint)
                        }
                    }
                    Text(tab.label, style = MaterialTheme.typography.labelSmall, color = tint)
                }
            }
        }
    }
}

private enum class ListIcon { Terminal, Host, Folder }

@Composable
private fun ListGlyph(icon: ListIcon, tint: Color) {
    Canvas(Modifier.size(if (icon == ListIcon.Folder) 13.dp else 18.dp)) {
        val u = size.minDimension / 18f
        val stroke = 1.55f * u
        fun line(x: Float, y: Float, ex: Float, ey: Float) =
            drawLine(tint, Offset(x * u, y * u), Offset(ex * u, ey * u), stroke, StrokeCap.Round)
        fun outline(path: Path) = drawPath(path, tint, style = Stroke(stroke, join = StrokeJoin.Round))
        when (icon) {
            ListIcon.Terminal -> {
                line(3f, 4f, 8f, 9f)
                line(8f, 9f, 3f, 13f)
                line(9.5f, 14f, 15.5f, 14f)
            }
            ListIcon.Host -> {
                outline(Path().apply { addRect(Rect(2f * u, 3f * u, 16f * u, 12f * u)) })
                line(1.5f, 15f, 16.5f, 15f)
            }
            ListIcon.Folder -> {
                outline(Path().apply {
                    moveTo(1.5f * u, 4.5f * u)
                    lineTo(7f * u, 4.5f * u)
                    lineTo(9.5f * u, 7f * u)
                    lineTo(16.5f * u, 7f * u)
                    lineTo(16.5f * u, 15f * u)
                    lineTo(1.5f * u, 15f * u)
                    close()
                })
            }
        }
    }
}
