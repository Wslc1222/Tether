package xyz.tether.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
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
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

internal fun sessionListPlugins(
    plugins: List<PluginSummary>,
    actions: PluginActions,
    hasRail: Boolean,
): List<PluginDrawerEntry> = plugins.mapNotNull { actions.drawerEntry(it, hasRail) }

@Composable
internal fun SessionListPane(
    connection: EndpointState,
    endpoint: RelayMacEndpoint,
    visible: Boolean,
    sessionTags: @Composable (String) -> Unit,
    currentSessionId: String?,
    currentWorkspaceId: String?,
    initialExpansion: () -> Map<String, Boolean>,
    onExpansionChanged: (Map<String, Boolean>) -> Unit,
    onOpenSession: (String) -> Unit,
    onNewSession: (String) -> Unit,
    onError: (String) -> Unit,
) {
    val palette = TetherPalette
    val state = connection.sessionState
    val hostKey = connection.hostKey ?: return
    val connected = connection.phase == ConnectionPhase.CONNECTED
    val pageLoads by endpoint.sessionPageLoads.collectAsStateWithLifecycle()
    val keyboard = LocalSoftwareKeyboardController.current
    val focusManager = LocalFocusManager.current
    val searchShape = RoundedCornerShape(12.dp)
    var expansion by remember { mutableStateOf(initialExpansion()) }
    var query by rememberSaveable { mutableStateOf("") }
    var searchFocused by remember { mutableStateOf(false) }
    val filter = SessionFilter.All
    val search = query.trim()
    val searching = search.isNotEmpty()
    val groups = state.workspaceGroups.sortedBy(WorkspaceGroup::sortOrder)
    val workspaces = state.workspaces.sortedBy(Workspace::sortOrder)
    val grouped = workspaces.groupBy { workspace -> workspace.groupId?.takeIf { id -> groups.any { it.id == id } } }
    val pendingIds = state.pendingSessionIds
    val workspaceNames = workspaces.associate { it.id to it.name }
    val runners = state.runners.associateBy(RunnerInfo::id)
    val searchKey = SessionPageKey(null, filter, search.takeIf(String::isNotEmpty))
    val searchPage = state.searchPages[searchKey]
    val searchLoad = pageLoads[SessionPageRequestKey(hostKey, searchKey)]
    val now = System.currentTimeMillis()

    fun expanded(id: String) = expansion["workspace:$id"] ?: state.defaultWorkspaceExpanded(id, currentWorkspaceId)
    fun groupExpanded(id: String) = expansion["group:$id"] ?: grouped[id].orEmpty().any { expanded(it.id) }
    fun setExpansion(next: Map<String, Boolean>) {
        expansion = next
        onExpansionChanged(next)
    }
    val sections = grouped.mapValues { (_, entries) ->
        entries.filter { filter == SessionFilter.All || state.workspaceFilterTotal(it.id, filter) > 0 }
    }
    val expandedKeys = if (!searching) sections.asSequence()
        .filter { (groupId, _) -> groupId == null || groupExpanded(groupId) }
        .flatMap { (_, entries) -> entries.asSequence() }
        .filter { expanded(it.id) }
        .map { SessionPageKey(it.id, filter) }
        .toList() else emptyList()
    val initialWorkspaces = expandedKeys.filter { key ->
        val id = requireNotNull(key.workspaceId)
        state.workspacePages[key] == null && !state.needsSessionPageRefresh(key) &&
            state.workspaceFilterTotal(id, filter) > 0 && state.workspaceSeed(id, filter).isEmpty() &&
            pageLoads[SessionPageRequestKey(hostKey, key)]?.error == null
    }
    LaunchedEffect(visible, connected, hostKey, state.snapshotGeneration, initialWorkspaces) {
        if (visible && connected) {
            initialWorkspaces.forEach { endpoint.requestSessionPage(hostKey, it) }
        }
    }
    LaunchedEffect(visible, connected, hostKey, searchKey, state.snapshotGeneration) {
        if (visible && connected && searching && searchPage == null && searchLoad?.error == null) {
            delay(SESSION_REFRESH_DEBOUNCE_MS)
            endpoint.requestSessionPage(hostKey, searchKey)
        }
    }
    val refreshKeys = if (visible && connected) {
        visibleSessionRefreshes(state, if (searching) listOf(searchKey) else expandedKeys) { key ->
            pageLoads[SessionPageRequestKey(hostKey, key)]
        }
    } else emptyList()
    LaunchedEffect(hostKey, state.snapshotGeneration, state.listRevision, refreshKeys) {
        if (refreshKeys.isNotEmpty()) {
            delay(SESSION_REFRESH_DEBOUNCE_MS)
            refreshKeys.forEach { endpoint.requestSessionPage(hostKey, it, SessionPageLoad.Refresh) }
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

    Column(Modifier.fillMaxSize().background(palette.sidebarBg).padding(top = 12.dp)) {
        Column(Modifier.padding(horizontal = 12.dp)) {
            BasicTextField(
                value = query,
                onValueChange = { query = it },
                singleLine = true,
                textStyle = MaterialTheme.typography.bodySmall.copy(color = palette.textPrimary),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),
                cursorBrush = SolidColor(palette.button),
                modifier = Modifier.fillMaxWidth().onFocusChanged { searchFocused = it.isFocused },
                decorationBox = { input ->
                    Row(
                        Modifier.fillMaxWidth().padding(bottom = 12.dp).heightIn(min = 44.dp)
                            .background(if (searchFocused) palette.canvasBg else palette.insetBg, searchShape)
                            .padding(start = 14.dp, end = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(Icons.Filled.Search, null, Modifier.size(16.dp), palette.textSecondary)
                        Box(Modifier.weight(1f)) {
                            if (query.isEmpty()) Text("搜索全量历史会话", style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
                            input()
                        }
                        if (query.isNotEmpty()) TouchIconButton({ query = "" }, Modifier.size(36.dp)) {
                            Icon(Icons.Filled.Close, "清除搜索", Modifier.size(16.dp), palette.textSecondary)
                        } else TouchIconButton(
                            modifier = Modifier.size(40.dp),
                            enabled = workspaces.isNotEmpty(),
                            onClick = {
                                setExpansion(
                                    groups.associate { "group:${it.id}" to !anyExpanded } +
                                        workspaces.associate { "workspace:${it.id}" to !anyExpanded },
                                )
                            },
                        ) {
                            Icon(
                                if (anyExpanded) Icons.Filled.KeyboardArrowUp else Icons.Filled.KeyboardArrowDown,
                                if (anyExpanded) "全部折叠" else "全部展开", tint = palette.textSecondary,
                            )
                        }
                    }
                },
            )
        }

        LazyColumn(Modifier.weight(1f).fillMaxWidth().padding(horizontal = 12.dp)) {
            if (searching) {
                val busy = searchLoad?.loading == true || (searchPage == null && searchLoad?.error == null)
                val stale = searchPage?.needsRefresh(state.listRevision) == true
                item(key = "search-summary") {
                    Column(Modifier.padding(vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        when {
                            !connected -> Text("连接主机后可搜索历史会话", color = palette.textSecondary, style = MaterialTheme.typography.bodySmall)
                            searchPage == null && busy -> CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                            else -> searchPage?.let { Text("${it.total} 个结果", color = palette.textSecondary, style = MaterialTheme.typography.bodySmall) }
                        }
                    }
                }
                items(searchPage?.ids.orEmpty().mapNotNull(state.sessions::get), key = { "search:${it.id}" }) { session ->
                    DrawerSessionRow(session, session.id == currentSessionId, session.id in pendingIds,
                        runners[session.runnerId], workspaceNames[session.workspaceId], now, sessionTags, endpoint, hostKey, onError) { onOpenSession(session.id) }
                }
                if (searchLoad?.error != null || searchPage?.hasMore == true || (busy && searchPage != null)) item(key = "search-more") {
                    DrawerPageButton(
                        label = when {
                            searchLoad?.error != null -> "搜索失败，点击重试"
                            busy -> "正在搜索…"
                            searchPage?.hasMore == true -> "更多搜索结果"
                            else -> "刷新搜索结果"
                        },
                        enabled = connected && !busy,
                        more = !busy && searchLoad?.error == null && searchPage?.hasMore == true,
                    ) {
                        val mode = when {
                            searchPage == null -> SessionPageLoad.Initial
                            (searchLoad?.error != null && stale) || !searchPage.hasMore -> SessionPageLoad.Refresh
                            else -> SessionPageLoad.More
                        }
                        endpoint.requestSessionPage(hostKey, searchKey, mode)
                    }
                }
            } else {
                val sectionLabels = groups.map { it.id to it.name } + (null to "")
                var hasWorkspace = false
                for ((groupId, name) in sectionLabels) {
                    val entries = sections[groupId].orEmpty()
                    if (entries.isEmpty()) continue
                    hasWorkspace = true
                    if (groupId != null) {
                        val open = groupExpanded(groupId)
                        item(key = "group:$groupId") {
                            Row(
                                Modifier.fillMaxWidth().heightIn(min = 40.dp).clip(RoundedCornerShape(12.dp))
                                    .clickable(role = Role.Button) {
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
                        val key = SessionPageKey(id, filter)
                        val page = state.workspacePages[key]
                        val open = expanded(id)
                        val activity = state.activity(id)
                        val total = state.workspaceFilterTotal(id, filter)
                        val load = pageLoads[SessionPageRequestKey(hostKey, key)]
                        val error = load?.error
                        val seed = if (page == null) state.workspaceSeed(id, filter) else emptyList()
                        val busy = load?.loading == true || (connected && page == null && total > 0 && seed.isEmpty() && error == null)
                        val stale = state.needsSessionPageRefresh(key)
                        item(key = "workspace:$id") {
                            Row(
                                Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Row(
                                    Modifier.weight(1f).clip(RoundedCornerShape(12.dp)).clickable(role = Role.Button) {
                                        setExpansion(expansion + ("workspace:$id" to !open))
                                    }.semantics { stateDescription = if (open) "已展开" else "已折叠" }
                                        .heightIn(min = 48.dp).padding(start = 6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                                ) {
                                    Icon(if (open) Icons.Filled.KeyboardArrowDown else Icons.AutoMirrored.Filled.KeyboardArrowRight, null,
                                        Modifier.size(16.dp), palette.textSecondary)
                                    PluginIcon(if (open) "folder-open" else "folder", palette.textSecondary, Modifier.size(16.dp))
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
                                Spacer(Modifier.size(8.dp))
                                TouchIconButton({ onNewSession(id) }, enabled = connected) {
                                    Icon(Icons.Filled.Add, "在 ${workspace.name} 新建会话", Modifier.size(17.dp), palette.textSecondary)
                                }
                            }
                        }
                        if (!open) continue
                        val visibleSessions = page?.ids?.mapNotNull(state.sessions::get)
                            ?.filter { it.workspaceId == id && filter.matches(it, pendingIds) } ?: seed
                        items(visibleSessions, key = { "session:$id:${it.id}" }) { session ->
                            DrawerSessionRow(session, session.id == currentSessionId, session.id in pendingIds,
                                runners[session.runnerId], null, now, sessionTags, endpoint, hostKey, onError) { onOpenSession(session.id) }
                        }
                        val remaining = (total - visibleSessions.size).coerceAtLeast(0)
                        val hasMore = page?.hasMore == true || remaining > 0
                        if (busy || error != null || hasMore) {
                            item(key = "more:$id") {
                                DrawerPageButton(
                                    label = when {
                                        error != null -> "加载失败，点击重试"
                                        busy -> "正在加载…"
                                        remaining > 0 -> "展开更多会话（还有 ${remaining} 条）"
                                        hasMore -> "展开更多会话"
                                        else -> "刷新会话列表"
                                    },
                                    enabled = connected && !busy,
                                    more = !busy && error == null && hasMore,
                                ) {
                                    val mode = when {
                                        error != null && stale -> SessionPageLoad.Refresh
                                        page != null || seed.isNotEmpty() -> SessionPageLoad.More
                                        else -> SessionPageLoad.Initial
                                    }
                                    endpoint.requestSessionPage(hostKey, key, mode)
                                }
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

    }
}

@Composable
private fun DrawerPageButton(label: String, enabled: Boolean, more: Boolean, onClick: () -> Unit) {
    val palette = TetherPalette
    val shape = RoundedCornerShape(9.dp)
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp).clip(shape).background(palette.railBg)
            .clickable(enabled, role = Role.Button, onClick = onClick)
            .heightIn(min = 48.dp).padding(horizontal = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.labelSmall, color = if (enabled) palette.button else palette.textSecondary)
        if (more) Text("+$SESSION_PAGE_SIZE", style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
    }
}

@Composable
private fun DrawerSessionRow(
    session: Session,
    selected: Boolean,
    pending: Boolean,
    runner: RunnerInfo?,
    workspace: String?,
    now: Long,
    sessionTags: @Composable (String) -> Unit,
    endpoint: SessionEndpoint,
    host: String,
    onError: (String) -> Unit,
    onClick: () -> Unit,
) {
    val palette = TetherPalette
    val shape = RoundedCornerShape(16.dp)
    val scope = rememberCoroutineScope()
    var reveal by remember { mutableStateOf(false) }
    var confirm by remember { mutableStateOf(false) }
    if (confirm) AlertDialog(onDismissRequest = { confirm = false },
        title = { Text("删除会话？") }, text = { Text(session.title) },
        confirmButton = {
            ActionPill("删除", background = palette.errorSoft, foreground = palette.errorText, minHeight = 44.dp) {
                confirm = false
                scope.launch { remoteAction(onError) { endpoint.deleteSession(session.id, host) } }
            }
        },
        dismissButton = { ActionPill("取消", minHeight = 44.dp) { confirm = false } })
    if (reveal) {
        Row(Modifier.fillMaxWidth().padding(vertical = 4.dp), horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f).clip(shape).background(palette.surfaceBg).clickable { reveal = false }
                .heightIn(min = 48.dp).padding(horizontal = 10.dp, vertical = 6.dp)) {
                Text(session.title.ifBlank { "未命名会话" }, style = MaterialTheme.typography.labelLarge,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text("收起操作", style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
            }
            if (session.status == SessionStatus.Running) ActionPill("停止", minHeight = 44.dp) {
                scope.launch { remoteAction(onError) { endpoint.cancelSession(session.id, host) } }
            }
            ActionPill("删除", background = palette.errorSoft, foreground = palette.errorText,
                minHeight = 44.dp) { confirm = true }
        }
        return
    }
    val bot = session.origin.botId?.takeUnless { it.isBlank() || it == "mobile" }
    val (status, statusColor) = when {
        pending -> "待处理" to palette.statusWarn
        session.status == SessionStatus.Running -> "运行中" to palette.statusOk
        session.status == SessionStatus.Failed -> "失败" to palette.statusErr
        session.status == SessionStatus.Cancelled -> "已停止" to palette.textSecondary
        session.origin.botId == "mobile" -> "手机" to palette.textSecondary
        else -> (if (bot == null) "本地" else null) to palette.textSecondary
    }
    val secondary = if (selected) palette.accentFg else palette.textSecondary
    val base = Modifier.horizontalAction(session.id) { if (it < 0) reveal = true }.fillMaxWidth().padding(vertical = 1.dp).clip(shape)
    Row(
        (if (selected) base.background(palette.button) else base)
            .selectable(selected = selected, role = Role.Button, onClick = onClick)
            .heightIn(min = 48.dp).padding(horizontal = 10.dp, vertical = 5.dp),
        verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(session.title.ifBlank { "未命名会话" }, style = MaterialTheme.typography.labelLarge,
                color = if (selected) palette.accentFg else palette.textPrimary,
                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                if (statusColor != palette.textSecondary) StatusDot(statusColor)
                Text(listOfNotNull(workspace, runner?.displayName ?: session.runnerId, status).joinToString(" · "),
                    Modifier.weight(1f, fill = false), style = MaterialTheme.typography.labelSmall,
                    color = secondary, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (bot != null) SourceTag(bot, Modifier.widthIn(max = 84.dp))
            }
        }
        Column(horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(1.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(relativeSessionTime(session.displayTimestamp, now), style = MaterialTheme.typography.labelSmall, color = secondary)
                TouchIconButton({ reveal = true }, Modifier.size(32.dp)) {
                    PluginIcon("ellipsis", secondary, Modifier.size(16.dp), "会话操作")
                }
            }
            sessionTags(session.id)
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
