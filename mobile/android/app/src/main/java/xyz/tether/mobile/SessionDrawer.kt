package xyz.tether.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import kotlin.math.roundToInt
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

@Composable
internal fun SessionDrawer(
    connection: EndpointState,
    endpoint: SessionEndpoint,
    visible: Boolean,
    currentSessionId: String?,
    currentWorkspaceId: String?,
    initialExpansion: () -> Map<String, Boolean>,
    onExpansionChanged: (Map<String, Boolean>) -> Unit,
    onOpenSession: (String) -> Unit,
    onNewSession: (String) -> Unit,
    onPickHost: () -> Unit,
    onStatus: () -> Unit,
    onSettings: () -> Unit,
) {
    val palette = TetherPalette
    val state = connection.sessionState
    val hostKey = connection.hostKey
    val connected = connection.phase == ConnectionPhase.CONNECTED
    val scope = rememberCoroutineScope()
    val keyboard = LocalSoftwareKeyboardController.current
    val focusManager = LocalFocusManager.current
    val searchShape = RoundedCornerShape(11.dp)
    val tint = if (connected) palette.statusOk else palette.textSecondary
    var expansion by remember { mutableStateOf(initialExpansion()) }
    var query by rememberSaveable { mutableStateOf("") }
    var searchFocused by remember { mutableStateOf(false) }
    var filter by rememberSaveable { mutableStateOf(SessionFilter.All) }
    val search = query.trim()
    val searching = search.isNotEmpty()
    val groups = state.workspaceGroups.sortedBy(WorkspaceGroup::sortOrder)
    val workspaces = state.workspaces.sortedBy(Workspace::sortOrder)
    val grouped = workspaces.groupBy { workspace -> workspace.groupId?.takeIf { id -> groups.any { it.id == id } } }
    val pendingIds = state.pendingSessionIds
    val sessionOrder = remember(pendingIds) { drawerSessionOrder(pendingIds) }
    val workspaceNames = workspaces.associate { it.id to it.name }
    val runnerNames = state.runners.associate { it.id to it.displayName }
    val failures = remember(connected) { mutableStateMapOf<SessionPageKey, String>() }
    val loading = remember(connected) { mutableStateMapOf<SessionPageKey, Boolean>() }
    // Keep membership from each RPC while reading the latest session and control data from state.
    var searchIds by remember(search, filter, connected) { mutableStateOf(emptyList<String>()) }
    var searchPage by remember(search, filter, connected) { mutableStateOf<SessionPage?>(null) }
    var searchError by remember(search, filter, connected) { mutableStateOf<String?>(null) }
    var searchOffset by remember(search, filter, connected) { mutableIntStateOf(0) }
    var searchAttempt by remember(search, filter, connected) { mutableIntStateOf(0) }
    val now = System.currentTimeMillis()

    fun expanded(id: String) = expansion["workspace:$id"] ?: state.defaultWorkspaceExpanded(id, currentWorkspaceId)
    fun groupExpanded(id: String) = expansion["group:$id"] ?: grouped[id].orEmpty().any { expanded(it.id) }
    fun setExpansion(next: Map<String, Boolean>) {
        expansion = next
        onExpansionChanged(next)
    }
    suspend fun loadWorkspace(key: SessionPageKey, offset: Int) {
        if (loading[key] == true) return
        loading[key] = true
        failures.remove(key)
        try {
            remoteAction({ failures[key] = it }) {
                endpoint.listSessions(key.workspaceId, key.filter, offset = offset, expectedHostKey = hostKey)
            }
        } finally {
            loading.remove(key)
        }
    }

    LaunchedEffect(visible, connected, search, filter, searchOffset, searchAttempt) {
        if (!visible || !connected || !searching) return@LaunchedEffect
        if (searchPage != null && searchOffset == 0 && searchError == null) return@LaunchedEffect
        searchError = null
        if (searchOffset == 0) delay(300)
        remoteAction({ searchError = it }) {
            val page = endpoint.listSessions(filter = filter.wire, query = search, offset = searchOffset, expectedHostKey = hostKey)
            searchIds = ((if (searchOffset == 0) emptyList() else searchIds) + page.sessions.map(Session::id)).distinct()
            searchPage = page
        }
    }
    LaunchedEffect(visible) {
        if (!visible && searchFocused) {
            focusManager.clearFocus()
            keyboard?.hide()
        }
    }

    val anyExpanded = grouped.any { (groupId, entries) ->
        (groupId == null || groupExpanded(groupId)) && entries.any { expanded(it.id) }
    }
    val accounts = state.accounts.associateBy(RunnerAccountInfo::runnerId)
    val quota = state.runners.filter(RunnerInfo::available).take(2).joinToString(" · ") { runner ->
        val account = accounts[runner.id]
        val used = account?.limits?.mapNotNull(AccountLimit::usedPercent)?.maxOrNull()
        when {
            used != null -> "${runner.displayName} 剩 ${(100 - used).coerceIn(0.0, 100.0).roundToInt()}%"
            account?.state == AccountState.SignedOut -> "${runner.displayName} 未登录"
            else -> "${runner.displayName} 就绪"
        }
    }

    Column(Modifier.fillMaxSize().imePadding().padding(top = 4.dp)) {
        Column(Modifier.padding(horizontal = 14.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(
                    Modifier.weight(1f).clip(searchShape).background(palette.surfaceBg).border(1.dp, palette.hairline, searchShape)
                        .clickable(role = Role.Button, onClick = onPickHost).heightIn(min = 42.dp).padding(horizontal = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(7.dp),
                ) {
                    StatusDot(tint)
                    Text(
                        connection.hostInfo?.hostName ?: "切换主机",
                        Modifier.weight(1f), style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold,
                        maxLines = 1, overflow = TextOverflow.Ellipsis,
                    )
                    connection.rttMs?.let { Text("${it}ms", color = tint, style = MaterialTheme.typography.labelSmall) }
                    Icon(Icons.Filled.KeyboardArrowDown, "切换主机", Modifier.size(16.dp), palette.textSecondary)
                }
                IconButton(
                    enabled = workspaces.isNotEmpty(),
                    onClick = {
                        setExpansion(
                            groups.associate { "group:${it.id}" to !anyExpanded } +
                                workspaces.associate { "workspace:${it.id}" to !anyExpanded },
                        )
                    },
                    modifier = Modifier.border(1.dp, palette.hairline, searchShape),
                ) {
                    Icon(
                        if (anyExpanded) Icons.Filled.KeyboardArrowUp else Icons.Filled.KeyboardArrowDown,
                        if (anyExpanded) "全部折叠" else "全部展开", tint = palette.textSecondary,
                    )
                }
            }
            BasicTextField(
                value = query,
                onValueChange = { query = it },
                singleLine = true,
                textStyle = MaterialTheme.typography.bodySmall.copy(color = palette.textPrimary),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),
                cursorBrush = SolidColor(palette.accent),
                modifier = Modifier.fillMaxWidth().onFocusChanged { searchFocused = it.isFocused }.padding(top = 6.dp),
                decorationBox = { input ->
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 38.dp).clip(searchShape).background(palette.surfaceBg)
                            .border(1.dp, if (searchFocused) palette.accent else palette.controlBorder, searchShape)
                            .padding(start = 10.dp, end = 5.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(Icons.Filled.Search, null, Modifier.size(16.dp), palette.textSecondary)
                        Box(Modifier.weight(1f)) {
                            if (query.isEmpty()) Text("搜索全量历史会话", style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
                            input()
                        }
                        if (query.isNotEmpty()) IconButton({ query = "" }, Modifier.size(34.dp)) {
                            Icon(Icons.Filled.Close, "清除搜索", Modifier.size(16.dp), palette.textSecondary)
                        }
                    }
                },
            )
            val running = if (state.workspaceActivity.isEmpty()) state.sessions.values.count { it.status == SessionStatus.Running }
                else workspaces.sumOf { state.activity(it.id).running }
            val counts = listOf(state.totalSessions, state.pendingCount, running)
            Row(
                Modifier.fillMaxWidth().selectableGroup().padding(vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                SessionFilter.entries.forEach { option ->
                    val active = option == filter
                    Row(
                        Modifier.clip(CircleShape).background(if (active) palette.accentSoft else palette.surfaceBg)
                            .border(1.dp, if (active) palette.accent else palette.hairline, CircleShape)
                            .selectable(active, role = Role.Tab) { filter = option }.heightIn(min = 30.dp).padding(horizontal = 9.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        if (option != SessionFilter.All) StatusDot(if (option == SessionFilter.Pending) palette.statusWarn else palette.statusOk)
                        Text(
                            "${option.label} ${counts[option.ordinal]}",
                            style = MaterialTheme.typography.labelSmall, color = if (active) palette.accent else palette.textPrimary,
                        )
                    }
                }
            }
            HorizontalDivider(color = palette.hairline)
        }

        LazyColumn(Modifier.weight(1f).fillMaxWidth().padding(horizontal = 14.dp)) {
            if (searching) {
                item(key = "search-summary") {
                    Column(Modifier.padding(vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        when {
                            !connected -> Text("连接主机后可搜索历史会话", color = palette.textSecondary, style = MaterialTheme.typography.bodySmall)
                            searchPage == null && searchError == null -> CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                            else -> searchPage?.let { Text("${it.total} 个结果", color = palette.textSecondary, style = MaterialTheme.typography.bodySmall) }
                        }
                    }
                }
                items(searchIds.mapNotNull(state.sessions::get), key = { "search:${it.id}" }) { session ->
                    DrawerSessionRow(session, session.id == currentSessionId, session.id in pendingIds,
                        runnerNames[session.runnerId], workspaceNames[session.workspaceId], now) { onOpenSession(session.id) }
                }
                if (searchError != null || searchPage?.hasMore == true) item(key = "search-more") {
                    val busy = searchError == null && searchPage?.offset != searchOffset
                    DrawerPageButton(
                        label = searchError?.let { "搜索失败，点击重试" }
                            ?: if (busy) "正在搜索…" else "更多搜索结果",
                        enabled = connected && !busy,
                        more = searchError == null,
                    ) {
                        if (searchError != null) searchAttempt++ else searchPage?.let { searchOffset = it.nextOffset }
                    }
                }
            } else {
                val sections = groups.map { it.id to it.name } + (null to "")
                var hasWorkspace = false
                for ((groupId, name) in sections) {
                    val entries = grouped[groupId].orEmpty().filter {
                        val activity = state.activity(it.id)
                        when (filter) {
                            SessionFilter.All -> true
                            SessionFilter.Pending -> activity.pending > 0
                            SessionFilter.Running -> activity.running > 0
                        }
                    }
                    if (entries.isEmpty()) continue
                    hasWorkspace = true
                    if (groupId != null) {
                        val open = groupExpanded(groupId)
                        item(key = "group:$groupId") {
                            Row(
                                Modifier.fillMaxWidth().heightIn(min = 34.dp).clickable(role = Role.Button) {
                                    setExpansion(expansion + ("group:$groupId" to !open))
                                }.semantics { stateDescription = if (open) "已展开" else "已折叠" },
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Icon(if (open) Icons.Filled.KeyboardArrowDown else Icons.AutoMirrored.Filled.KeyboardArrowRight, null,
                                    Modifier.size(15.dp), palette.textSecondary)
                                Text(name, Modifier.weight(1f), style = MaterialTheme.typography.labelMedium,
                                    color = palette.textSecondary, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                Text("${entries.size} 工作区 · ${entries.sumOf { state.workspaceTotal(it.id) }} 会话",
                                    style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
                            }
                        }
                        if (!open) continue
                    }
                    for (workspace in entries) {
                        val id = workspace.id
                        val key = SessionPageKey(id, filter.wire)
                        val page = state.workspacePages[key]
                        val open = expanded(id)
                        val activity = state.activity(id)
                        val total = when (filter) {
                            SessionFilter.All -> state.workspaceTotal(id)
                            SessionFilter.Pending -> activity.pending
                            SessionFilter.Running -> activity.running
                        }
                        val error = failures[key]
                        val busy = loading[key] == true
                        item(key = "workspace:$id") {
                            LaunchedEffect(visible, connected, key, open, page == null) {
                                if (visible && connected && open && page == null && failures[key] == null) loadWorkspace(key, 0)
                            }
                            Row(
                                Modifier.fillMaxWidth().padding(top = 5.dp).clip(searchShape)
                                    .background(if (open) palette.sidebarBg else palette.surfaceBg)
                                    .border(1.dp, if (open) palette.sidebarBg else palette.hairline, searchShape),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Row(
                                    Modifier.weight(1f).clickable(role = Role.Button) {
                                        setExpansion(expansion + ("workspace:$id" to !open))
                                    }.semantics { stateDescription = if (open) "已展开" else "已折叠" }
                                        .heightIn(min = 40.dp).padding(start = 6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                                ) {
                                    Icon(if (open) Icons.Filled.KeyboardArrowDown else Icons.AutoMirrored.Filled.KeyboardArrowRight, null,
                                        Modifier.size(16.dp), palette.textSecondary)
                                    Text(workspace.name, Modifier.weight(1f), style = MaterialTheme.typography.labelLarge,
                                        fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    if (activity.pending > 0) StatusPill("${activity.pending} 待批", palette.statusWarn)
                                    if (activity.running > 0) StatusPill("${activity.running} 运行", palette.statusOk)
                                    if (!open && activity.pending == 0 && activity.running == 0 && activity.latestUpdatedAtMs > 0) {
                                        Text(relativeSessionTime(activity.latestUpdatedAtMs, now), style = MaterialTheme.typography.labelSmall,
                                            color = palette.textSecondary)
                                    }
                                    Text(total.toString(), style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
                                }
                                IconButton({ onNewSession(id) }, Modifier.size(40.dp), enabled = connected) {
                                    Icon(Icons.Filled.Add, "在 ${workspace.name} 新建会话", Modifier.size(17.dp), palette.textSecondary)
                                }
                            }
                        }
                        if (!open) continue
                        val matches = state.sessions.values.filter { it.workspaceId == id && filter.matches(it, pendingIds) }
                        val visibleSessions = if (page == null) matches.sortedWith(sessionOrder).take(SESSION_PAGE_SIZE) else {
                            val loadedIds = page.ids.toSet()
                            val boundary = page.ids.lastOrNull()?.let(state.sessions::get)
                            (if (page.hasMore) matches.filter { session ->
                                session.id in loadedIds || (boundary != null && sessionOrder.compare(session, boundary) < 0)
                            } else matches).sortedWith(sessionOrder)
                        }
                        items(visibleSessions, key = { "session:$id:${it.id}" }) { session ->
                            DrawerSessionRow(session, session.id == currentSessionId, session.id in pendingIds,
                                runnerNames[session.runnerId], null, now) { onOpenSession(session.id) }
                        }
                        val remaining = (total - visibleSessions.size).coerceAtLeast(0)
                        if (busy || error != null || page?.hasMore == true || remaining > 0) {
                            item(key = "more:$id") {
                                DrawerPageButton(
                                    label = when {
                                        error != null -> "加载失败，点击重试"
                                        busy || (page == null && connected) -> "正在加载…"
                                        remaining > 0 -> "展开更多会话（还有 ${remaining} 条）"
                                        else -> "展开更多会话"
                                    },
                                    enabled = connected && !busy && (error != null || page != null),
                                    more = !busy && error == null,
                                ) { scope.launch { loadWorkspace(key, page?.nextOffset ?: 0) } }
                            }
                        }
                        if (page != null && visibleSessions.isEmpty() && !busy) item(key = "empty:$id") {
                            Text("暂无会话", Modifier.padding(start = 13.dp, top = 6.dp, bottom = 8.dp),
                                style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
                        }
                    }
                }
                if (!hasWorkspace) item(key = "empty") {
                    Text(
                        when {
                            !connected -> "主机连接后显示工作区"
                            filter == SessionFilter.Pending -> "暂无待处理会话"
                            filter == SessionFilter.Running -> "暂无运行中的会话"
                            else -> "Mac 上暂无工作区"
                        },
                        Modifier.padding(vertical = 14.dp), style = MaterialTheme.typography.bodySmall, color = palette.textSecondary,
                    )
                }
            }
        }

        HorizontalDivider(color = palette.hairline)
        Row(
            Modifier.fillMaxWidth().background(palette.railBg).padding(horizontal = 14.dp, vertical = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Row(
                Modifier.weight(1f).clip(searchShape).background(palette.surfaceBg).border(1.dp, palette.hairline, searchShape)
                    .clickable(role = Role.Button, onClick = onStatus).heightIn(min = 48.dp).padding(horizontal = 10.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Box {
                    PanelGlyph(PanelIcon.Mac, palette.textPrimary, Modifier.size(21.dp))
                    StatusDot(tint, Modifier.align(Alignment.TopEnd))
                }
                Column(Modifier.weight(1f)) {
                    Text("主机状态与额度", style = MaterialTheme.typography.labelLarge, maxLines = 1)
                    Text(if (connected) quota.ifEmpty { "主机在线" } else "主机未连接",
                        style = MaterialTheme.typography.labelSmall, color = palette.textSecondary,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, Modifier.size(17.dp), palette.textSecondary)
            }
            IconButton(onSettings, Modifier.border(1.dp, palette.hairline, searchShape)) {
                Icon(Icons.Filled.Settings, "设置", tint = palette.textSecondary)
            }
        }
    }
}

@Composable
private fun DrawerPageButton(label: String, enabled: Boolean, more: Boolean, onClick: () -> Unit) {
    val palette = TetherPalette
    val shape = RoundedCornerShape(9.dp)
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp).clip(shape).background(palette.railBg)
            .border(1.dp, palette.hairline, shape).clickable(enabled, role = Role.Button, onClick = onClick)
            .heightIn(min = 34.dp).padding(horizontal = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.labelSmall, color = if (enabled) palette.accent else palette.textSecondary)
        if (more) Text("+$SESSION_PAGE_SIZE", style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
    }
}

@Composable
private fun DrawerSessionRow(
    session: Session,
    selected: Boolean,
    pending: Boolean,
    runner: String?,
    workspace: String?,
    now: Long,
    onClick: () -> Unit,
) {
    val palette = TetherPalette
    val shape = RoundedCornerShape(10.dp)
    val (status, statusColor) = when {
        pending -> "待处理" to palette.statusWarn
        session.status == SessionStatus.Running -> "运行中" to palette.statusOk
        session.status == SessionStatus.Failed -> "失败" to palette.statusErr
        session.status == SessionStatus.Cancelled -> "已停止" to palette.textSecondary
        session.origin.brainId == "mobile" -> "手机" to palette.textSecondary
        else -> (session.origin.brainId ?: "本地") to palette.textSecondary
    }
    val base = Modifier.fillMaxWidth().padding(vertical = 1.dp).clip(shape)
    Row(
        (if (selected) base.background(palette.accentSoft).border(1.dp, palette.accent, shape) else base)
            .selectable(selected = selected, role = Role.Button, onClick = onClick)
            .heightIn(min = 48.dp).padding(horizontal = 10.dp, vertical = 5.dp),
        verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        StatusDot(RunnerColor(session.runnerId), Modifier.padding(top = 6.dp))
        Column(Modifier.weight(1f)) {
            Text(session.title.ifBlank { "未命名会话" }, style = MaterialTheme.typography.labelLarge,
                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(listOfNotNull(workspace, runner ?: session.runnerId, status).joinToString(" · "),
                style = MaterialTheme.typography.labelSmall, color = palette.textSecondary, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        Column(horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(relativeSessionTime(session.displayTimestamp, now), style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
            if (statusColor != palette.textSecondary) StatusDot(statusColor)
        }
    }
}

private val sessionDateFormat = DateTimeFormatter.ofPattern("M月d日")

internal fun relativeSessionTime(timestamp: Long, now: Long): String {
    if (timestamp <= 0L) return ""
    val mins = ((now - timestamp) / 60_000).coerceAtLeast(0)
    return when {
        mins < 1 -> "刚刚"
        mins < 60 -> "${mins}分前"
        mins < 1_440 -> "${mins / 60}小时前"
        mins < 10_080 -> "${mins / 1_440}天前"
        else -> Instant.ofEpochMilli(timestamp).atZone(ZoneId.systemDefault()).format(sessionDateFormat)
    }
}
