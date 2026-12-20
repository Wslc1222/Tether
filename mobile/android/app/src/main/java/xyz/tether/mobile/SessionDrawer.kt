package xyz.tether.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.widthIn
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
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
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
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import kotlin.math.roundToInt
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay

internal data class DrawerQuota(val name: String, val value: String)

internal fun drawerQuotas(runners: List<RunnerInfo>, accounts: List<RunnerAccountInfo>): List<DrawerQuota> {
    val byId = accounts.associateBy(RunnerAccountInfo::runnerId)
    return runners.filter(RunnerInfo::available).take(2).map { runner ->
        val account = byId[runner.id]
        val used = account?.limits?.mapNotNull(AccountLimit::usedPercent)?.maxOrNull()
        val value = when {
            used != null -> "${(100 - used).coerceIn(0.0, 100.0).roundToInt()}%"
            account?.state == AccountState.SignedOut -> "未登录"
            else -> "就绪"
        }
        DrawerQuota(runner.displayName, value)
    }
}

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
    pluginActions: PluginActions,
    onPlugin: (PluginDrawerEntry) -> Unit,
    sessionTags: @Composable (String) -> Unit,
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
    val hasRail = LocalWindowClass.current != TetherWindowClass.Compact
    val state = connection.sessionState
    val hostKey = connection.hostKey
    val connected = connection.phase == ConnectionPhase.CONNECTED
    val pageLoads by endpoint.sessionPageLoads.collectAsStateWithLifecycle()
    val keyboard = LocalSoftwareKeyboardController.current
    val focusManager = LocalFocusManager.current
    val searchShape = RoundedCornerShape(10.dp)
    val filterShape = RoundedCornerShape(9.dp)
    val tint = if (connected) palette.statusOk else palette.textSecondary
    var expansion by remember { mutableStateOf(initialExpansion()) }
    var query by rememberSaveable { mutableStateOf("") }
    var pluginExpansion by rememberSaveable { mutableStateOf<Boolean?>(null) }
    var searchFocused by remember { mutableStateOf(false) }
    var filter by rememberSaveable { mutableStateOf(SessionFilter.All) }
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
    val searchLoad = hostKey?.let { pageLoads[SessionPageRequestKey(it, searchKey)] }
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
            hostKey?.let { pageLoads[SessionPageRequestKey(it, key)]?.error } == null
    }
    LaunchedEffect(visible, connected, hostKey, state.snapshotGeneration, initialWorkspaces) {
        if (visible && connected && hostKey != null) {
            initialWorkspaces.forEach { endpoint.requestSessionPage(hostKey, it) }
        }
    }
    LaunchedEffect(visible, connected, hostKey, searchKey, state.snapshotGeneration) {
        if (visible && connected && hostKey != null && searching && searchPage == null && searchLoad?.error == null) {
            delay(SESSION_REFRESH_DEBOUNCE_MS)
            endpoint.requestSessionPage(hostKey, searchKey)
        }
    }
    val refreshKeys = if (visible && connected && hostKey != null) {
        visibleSessionRefreshes(state, if (searching) listOf(searchKey) else expandedKeys) { key ->
            pageLoads[SessionPageRequestKey(hostKey, key)]
        }
    } else emptyList()
    LaunchedEffect(hostKey, state.snapshotGeneration, state.listRevision, refreshKeys) {
        if (hostKey != null && refreshKeys.isNotEmpty()) {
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
    val quotas = drawerQuotas(state.runners, state.accounts)

    Column(Modifier.fillMaxSize().background(palette.sidebarBg).imePadding().padding(top = 4.dp)) {
        Column(Modifier.padding(horizontal = 12.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(
                    Modifier.weight(1f).clickable(role = Role.Button, onClick = onPickHost)
                        .padding(vertical = 4.dp).background(palette.surfaceBg, searchShape)
                        .border(1.dp, palette.hairline, searchShape).heightIn(min = 40.dp).padding(horizontal = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    StatusDot(tint)
                    Text(
                        connection.hostInfo?.hostName?.let(::shortHostName) ?: "切换主机",
                        Modifier.weight(1f), style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold,
                        maxLines = 1, overflow = TextOverflow.Ellipsis,
                    )
                    connection.rttMs?.let { Text("${it} ms", color = tint, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.labelSmall) }
                    Icon(Icons.Filled.KeyboardArrowDown, "切换主机", Modifier.size(16.dp), palette.textSecondary)
                }
                TouchIconButton(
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
            BasicTextField(
                value = query,
                onValueChange = { query = it },
                singleLine = true,
                textStyle = MaterialTheme.typography.bodySmall.copy(color = palette.textPrimary),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),
                cursorBrush = SolidColor(palette.accent),
                modifier = Modifier.fillMaxWidth().onFocusChanged { searchFocused = it.isFocused },
                decorationBox = { input ->
                    Row(
                        Modifier.fillMaxWidth().padding(vertical = 5.dp).heightIn(min = 38.dp).background(palette.surfaceBg, searchShape)
                            .border(1.dp, if (searchFocused) palette.accent else palette.hairline, searchShape)
                            .padding(start = 10.dp, end = 5.dp),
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
                        }
                    }
                },
            )
            val running = if (state.workspaceActivity.isEmpty()) state.sessions.values.count { it.status == SessionStatus.Running }
                else workspaces.sumOf { state.activity(it.id).running }
            val counts = listOf(state.totalSessions, state.pendingCount, running)
            Row(
                Modifier.fillMaxWidth().selectableGroup(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                SessionFilter.entries.forEach { option ->
                    val active = option == filter
                    Row(
                        Modifier.weight(1f).selectable(active, role = Role.Tab) { filter = option }
                            .padding(vertical = 8.dp)
                            .background(if (active) palette.accentSoft else palette.surfaceBg, filterShape)
                            .border(1.dp, if (active) palette.accent else palette.hairline, filterShape)
                            .heightIn(min = 32.dp).padding(horizontal = 3.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterHorizontally),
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

        LazyColumn(Modifier.weight(1f).fillMaxWidth().padding(horizontal = 12.dp)) {
            val plugins = sessionListPlugins(state.plugins, pluginActions, hasRail)
            if (plugins.isNotEmpty()) item(key = "plugins") {
                val showPlugins = pluginExpansion ?: (plugins.size <= 4)
                Row(
                    Modifier.fillMaxWidth().clickable(role = Role.Button) { pluginExpansion = !showPlugins }
                        .heightIn(min = 40.dp).padding(horizontal = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    Icon(if (showPlugins) Icons.Filled.KeyboardArrowDown else Icons.AutoMirrored.Filled.KeyboardArrowRight,
                        null, Modifier.size(16.dp), palette.textSecondary)
                    Text("插件 · ${plugins.size}", Modifier.weight(1f), style = MaterialTheme.typography.labelMedium,
                        color = palette.textSecondary)
                    Text(if (showPlugins) "收起" else "展开", style = MaterialTheme.typography.labelSmall, color = palette.accent)
                }
                if (showPlugins) Column(Modifier.padding(bottom = 5.dp)) {
                    plugins.chunked(2).forEach { group ->
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            for (entry in group) {
                                val p = entry.plugin
                                val source = p.rail ?: entry.action
                                val shape = RoundedCornerShape(10.dp)
                                Row(
                                    Modifier.weight(1f).clickable(enabled = connected, role = Role.Button) { onPlugin(entry) }
                                        .padding(vertical = 3.dp).heightIn(min = 36.dp)
                                        .background(palette.surfaceBg, shape).border(1.dp, palette.hairline, shape)
                                        .padding(horizontal = 8.dp),
                                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    PluginIcon(source?.str("icon")?.ifBlank { null } ?: p.icon,
                                        palette.textSecondary, Modifier.size(16.dp))
                                    Text(source?.str("label").orEmpty().ifBlank { p.name }, Modifier.weight(1f),
                                        style = MaterialTheme.typography.labelMedium, color = palette.textPrimary,
                                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    PluginBadge(entry.action?.let { p.headerBadges.obj(it.str("id")) } ?: p.railBadge)
                                }
                            }
                            if (group.size == 1) Spacer(Modifier.weight(1f))
                        }
                    }
                }
                HorizontalDivider(color = palette.hairline)
            }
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
                        runners[session.runnerId], workspaceNames[session.workspaceId], now, sessionTags) { onOpenSession(session.id) }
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
                        if (hostKey != null) {
                            val mode = when {
                                searchPage == null -> SessionPageLoad.Initial
                                (searchLoad?.error != null && stale) || !searchPage.hasMore -> SessionPageLoad.Refresh
                                else -> SessionPageLoad.More
                            }
                            endpoint.requestSessionPage(hostKey, searchKey, mode)
                        }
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
                                Modifier.fillMaxWidth().heightIn(min = 40.dp).clickable(role = Role.Button) {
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
                        val load = hostKey?.let { pageLoads[SessionPageRequestKey(it, key)] }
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
                                    Modifier.weight(1f).clickable(role = Role.Button) {
                                        setExpansion(expansion + ("workspace:$id" to !open))
                                    }.semantics { stateDescription = if (open) "已展开" else "已折叠" }
                                        .heightIn(min = 48.dp).padding(start = 6.dp),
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
                                runners[session.runnerId], null, now, sessionTags) { onOpenSession(session.id) }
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
                                    if (hostKey != null) {
                                        val mode = when {
                                            error != null && stale -> SessionPageLoad.Refresh
                                            page != null || seed.isNotEmpty() -> SessionPageLoad.More
                                            else -> SessionPageLoad.Initial
                                        }
                                        endpoint.requestSessionPage(hostKey, key, mode)
                                    }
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

        HorizontalDivider(color = palette.hairline)
        Row(
            Modifier.fillMaxWidth().background(palette.railBg).padding(horizontal = 12.dp, vertical = 4.dp),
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
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text("主机状态与额度", Modifier.weight(1f), style = MaterialTheme.typography.labelLarge, maxLines = 1)
                        Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, Modifier.size(16.dp), palette.textSecondary)
                    }
                    val style = MaterialTheme.typography.labelSmall
                    if (connected && quotas.isNotEmpty()) {
                        // 先测量不可截断的数字与分隔符，仅让名称分配剩余宽度。
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            quotas.forEachIndexed { index, quota ->
                                if (index > 0) Text(" · ", style = style, color = palette.textSecondary)
                                Text(quota.name, Modifier.weight(quota.name.length + 1f, fill = false),
                                    style = style, color = palette.textSecondary, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                Text(" ${quota.value}", style = style, color = palette.textSecondary, maxLines = 1)
                            }
                        }
                    } else {
                        Text(if (connected) "主机在线" else "主机未连接", style = style, color = palette.textSecondary)
                    }
                }
            }
            if (!hasRail) TouchIconButton(onSettings, Modifier.border(1.dp, palette.hairline, searchShape)) {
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
            .heightIn(min = 48.dp).padding(horizontal = 10.dp),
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
    runner: RunnerInfo?,
    workspace: String?,
    now: Long,
    sessionTags: @Composable (String) -> Unit,
    onClick: () -> Unit,
) {
    val palette = TetherPalette
    val shape = RoundedCornerShape(10.dp)
    val bot = session.origin.botId?.takeUnless { it.isBlank() || it == "mobile" }
    val (status, statusColor) = when {
        pending -> "待处理" to palette.statusWarn
        session.status == SessionStatus.Running -> "运行中" to palette.statusOk
        session.status == SessionStatus.Failed -> "失败" to palette.statusErr
        session.status == SessionStatus.Cancelled -> "已停止" to palette.textSecondary
        session.origin.botId == "mobile" -> "手机" to palette.textSecondary
        else -> (if (bot == null) "本地" else null) to palette.textSecondary
    }
    val base = Modifier.fillMaxWidth().padding(vertical = 1.dp).clip(shape)
    Row(
        (if (selected) base.background(palette.accentSoft).border(1.dp, palette.accent, shape) else base)
            .selectable(selected = selected, role = Role.Button, onClick = onClick)
            .heightIn(min = 48.dp).padding(horizontal = 10.dp, vertical = 5.dp),
        verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        RunnerGlyph(session.runnerId, Modifier.padding(top = 2.dp),
            tint = palette.runnerColor(session.runnerId, runner?.brand))
        Column(Modifier.weight(1f)) {
            Text(session.title.ifBlank { "未命名会话" }, style = MaterialTheme.typography.labelLarge,
                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(listOfNotNull(workspace, runner?.displayName ?: session.runnerId, status).joinToString(" · "),
                    Modifier.weight(1f, fill = false), style = MaterialTheme.typography.labelSmall,
                    color = palette.textSecondary, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (bot != null) SourceTag(bot, Modifier.widthIn(max = 84.dp))
            }
        }
        Column(horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(1.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                if (statusColor != palette.textSecondary) StatusDot(statusColor)
                Text(relativeSessionTime(session.displayTimestamp, now), style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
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
