package xyz.tether.mobile

import android.text.format.DateUtils
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlin.math.roundToInt
import kotlinx.coroutines.launch

@Composable
internal fun HostStatusScreen(
    endpoint: SessionEndpoint,
    notificationsEnabled: Boolean,
    onNotificationsChanged: (Boolean) -> Unit,
    onPickHost: () -> Unit,
    onError: (String) -> Unit,
    modifier: Modifier = Modifier,
    onReconnect: (() -> Unit)? = null,
    onOpenSettings: (() -> Unit)? = null,
) {
    val connection by endpoint.state.collectAsStateWithLifecycle()
    val state = connection.sessionState
    val host = connection.hostInfo
    val connected = connection.phase == ConnectionPhase.CONNECTED
    val palette = TetherPalette
    val windowClass = LocalWindowClass.current
    val scope = rememberCoroutineScope()
    var refreshing by remember(connection.hostKey) { mutableStateOf(false) }

    val runnerById = state.runners.associateBy { it.id }
    val botStatuses = state.botStatuses.associateBy { it.botId }
    val botIds = (state.bots.map { it.id } + botStatuses.keys).distinct()

    fun refreshAccounts() {
        if (refreshing || !connected) return
        refreshing = true
        val hostKey = connection.hostKey
        scope.launch {
            try {
                remoteAction(onError) { endpoint.refreshAccounts(expectedHostKey = hostKey) }
            } finally {
                refreshing = false
            }
        }
    }

    val topActionRow: @Composable () -> Unit = {
        Row(
            Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.End,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            OutlinedButton(
                onClick = onPickHost,
                modifier = Modifier.heightIn(min = 48.dp),
                shape = CircleShape,
                border = BorderStroke(1.dp, palette.controlBorder),
                colors = ButtonDefaults.outlinedButtonColors(contentColor = palette.textPrimary),
                contentPadding = PaddingValues(horizontal = 16.dp, vertical = 10.dp),
            ) {
                PanelGlyph(PanelIcon.Mac, palette.textSecondary, Modifier.size(16.dp))
                Text("切换主机", Modifier.padding(start = 8.dp))
            }
        }
    }

    val overviewCard: @Composable () -> Unit = {
        HostOverviewCard(
            connection = connection,
            connected = connected,
            host = host,
            pendingCount = state.pendingCount,
            onReconnect = onReconnect,
        )
    }

    val accountsCard: @Composable () -> Unit = {
        AccountsQuotaCard(
            accounts = state.accounts,
            runnerById = runnerById,
            connected = connected,
            refreshing = refreshing,
            onRefresh = ::refreshAccounts,
        )
    }

    val botsCard: @Composable () -> Unit = {
        BotBridgeCard(
            botIds = botIds,
            bots = state.bots,
            botStatuses = botStatuses,
            connected = connected,
        )
    }

    val notificationsCard: @Composable () -> Unit = {
        NotificationsCard(
            notificationsEnabled = notificationsEnabled,
            onNotificationsChanged = onNotificationsChanged,
        )
    }

    val permissionQuickCard: @Composable (() -> Unit)? = onOpenSettings?.let { openSettings ->
        {
            PermissionQuickCard(
                mode = state.permissionMode,
                connected = connected,
                onClick = openSettings,
            )
        }
    }

    if (windowClass == TetherWindowClass.Expanded) {
        Box(modifier.fillMaxSize().background(palette.canvasBg)) {
            AdaptivePageContainer(maxWidth = 1120.dp) {
                Column(
                    Modifier.fillMaxSize()
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = 24.dp, vertical = 16.dp),
                    verticalArrangement = Arrangement.spacedBy(16.dp),
                ) {
                    topActionRow()
                    Row(
                        Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(16.dp),
                        verticalAlignment = Alignment.Top,
                    ) {
                        Column(
                            Modifier.weight(1.15f),
                            verticalArrangement = Arrangement.spacedBy(16.dp),
                        ) {
                            overviewCard()
                            accountsCard()
                        }
                        Column(
                            Modifier.weight(0.85f),
                            verticalArrangement = Arrangement.spacedBy(16.dp),
                        ) {
                            botsCard()
                            notificationsCard()
                            permissionQuickCard?.invoke()
                        }
                    }
                }
            }
        }
    } else {
        Box(modifier.fillMaxSize().background(palette.canvasBg)) {
            AdaptivePageContainer {
                LazyColumn(
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    item(key = "actions") { topActionRow() }
                    item(key = "overview") { overviewCard() }
                    item(key = "accounts") { accountsCard() }
                    item(key = "bots") { botsCard() }
                    item(key = "notifications") { notificationsCard() }
                    if (permissionQuickCard != null) {
                        item(key = "permission") { permissionQuickCard() }
                    }
                }
            }
        }
    }
}

@Composable
private fun HostOverviewCard(
    connection: EndpointState,
    connected: Boolean,
    host: HostInfo?,
    pendingCount: Int,
    onReconnect: (() -> Unit)?,
) {
    val palette = TetherPalette
    val details = host?.let {
        listOf(
            it.osVersion,
            it.tetherVersion.takeIf(String::isNotBlank)?.let { ver -> "Tether $ver" }.orEmpty(),
        ).filter(String::isNotBlank).joinToString(" · ")
    }.orEmpty()
    val (statusLabel, statusColor) = when (connection.phase) {
        ConnectionPhase.CONNECTED -> "已连接" to palette.statusOk
        ConnectionPhase.CONNECTING -> "连接中" to palette.accent
        ConnectionPhase.AUTHENTICATING -> "认证中" to palette.accent
        ConnectionPhase.RECONNECTING -> "重连中" to palette.statusWarn
        ConnectionPhase.HOST_OFFLINE -> "主机离线" to palette.textSecondary
        ConnectionPhase.ERROR -> "连接失败" to palette.statusErr
        ConnectionPhase.DISCONNECTED -> "未连接" to palette.textSecondary
    }
    val canReconnect = onReconnect != null && connection.phase in setOf(
        ConnectionPhase.ERROR,
        ConnectionPhase.DISCONNECTED,
        ConnectionPhase.HOST_OFFLINE,
    )

    TetherCard {
        Row(
            Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                Modifier.size(40.dp).background(
                    if (connected) palette.accentSoft else palette.insetBg,
                    MaterialTheme.shapes.medium,
                ),
                contentAlignment = Alignment.Center,
            ) {
                PanelGlyph(
                    PanelIcon.Mac,
                    if (connected) palette.accent else palette.textSecondary,
                    Modifier.size(20.dp),
                )
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    host?.hostName ?: "未选择主机",
                    style = MaterialTheme.typography.titleMedium,
                    color = palette.textPrimary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (details.isNotEmpty()) {
                    Text(
                        details,
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        color = palette.textSecondary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            StatusPill(statusLabel, statusColor)
        }
        Spacer(Modifier.height(14.dp))
        Row(
            Modifier.fillMaxWidth().height(IntrinsicSize.Min),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            HostMetric(
                label = "中继延迟",
                value = connection.rttMs?.let { "$it ms" } ?: "—",
                modifier = Modifier.weight(1f),
                numeric = true,
            )
            HostMetric(
                label = "待回复",
                value = if (connected) "$pendingCount 个" else "—",
                modifier = Modifier.weight(1f),
                numeric = true,
            )
            HostMetric(
                label = "传输通道",
                value = host?.transport?.ifBlank { "—" } ?: "—",
                modifier = Modifier.weight(1f),
            )
        }
        connection.error?.let { detail ->
            Spacer(Modifier.height(10.dp))
            Row(
                Modifier.fillMaxWidth()
                    .clip(MaterialTheme.shapes.medium)
                    .background(palette.errorSoft)
                    .padding(horizontal = 12.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                PluginIcon("circle-alert", palette.errorText, Modifier.size(16.dp))
                Text(detail, style = MaterialTheme.typography.bodySmall, color = palette.errorText)
            }
        }
        if (canReconnect) {
            Spacer(Modifier.height(8.dp))
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                TextButton(
                    onClick = onReconnect,
                    modifier = Modifier.heightIn(min = 48.dp),
                ) {
                    PluginIcon("refresh-cw", palette.accent, Modifier.size(16.dp))
                    Text("重新连接", Modifier.padding(start = 6.dp), color = palette.accent)
                }
            }
        }
    }
}

@Composable
private fun AccountsQuotaCard(
    accounts: List<RunnerAccountInfo>,
    runnerById: Map<String, RunnerInfo>,
    connected: Boolean,
    refreshing: Boolean,
    onRefresh: () -> Unit,
) {
    val palette = TetherPalette
    TetherCard {
        Row(
            Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(1.dp)) {
                Text("执行器与账号额度", style = MaterialTheme.typography.titleMedium, color = palette.textPrimary)
                Text(
                    if (connected) "${accounts.size} 个执行器账号" else "等待连接主机",
                    style = MaterialTheme.typography.bodySmall,
                    color = palette.textSecondary,
                )
            }
            TouchIconButton(onClick = onRefresh, enabled = connected && !refreshing) {
                if (refreshing) {
                    CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = palette.accent)
                } else {
                    Icon(
                        Icons.Default.Refresh,
                        contentDescription = "刷新账号额度",
                        tint = if (connected) palette.textPrimary else palette.textMuted,
                        modifier = Modifier.size(20.dp),
                    )
                }
            }
        }
        HorizontalDivider(Modifier.padding(vertical = 10.dp), color = palette.hairline)
        if (accounts.isEmpty()) {
            Text(
                if (connected) "主机暂无账号额度数据" else "连接主机后查看账号额度",
                style = MaterialTheme.typography.bodyMedium,
                color = palette.textSecondary,
            )
        } else {
            accounts.forEachIndexed { index, account ->
                if (index != 0) HorizontalDivider(Modifier.padding(vertical = 12.dp), color = palette.hairline)
                val runner = runnerById[account.runnerId]
                AccountQuota(
                    account = account,
                    runner = runner,
                    runnerName = runner?.displayName ?: account.runnerId,
                )
            }
        }
    }
}

@Composable
private fun BotBridgeCard(
    botIds: List<String>,
    bots: List<BotDescriptor>,
    botStatuses: Map<String, BotStatus>,
    connected: Boolean,
) {
    val palette = TetherPalette
    TetherCard {
        Row(
            Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            PluginIcon("bot", palette.botAccent, Modifier.size(18.dp))
            Text("桌面端 Bot 桥接", style = MaterialTheme.typography.titleMedium, color = palette.textPrimary)
        }
        HorizontalDivider(Modifier.padding(vertical = 10.dp), color = palette.hairline)
        if (botIds.isEmpty()) {
            Text(
                if (connected) "主机暂无 Bot 桥接" else "连接主机后查看桥接状态",
                style = MaterialTheme.typography.bodyMedium,
                color = palette.textSecondary,
            )
        } else {
            botIds.forEachIndexed { index, id ->
                if (index != 0) HorizontalDivider(Modifier.padding(vertical = 10.dp), color = palette.hairline)
                val status = botStatuses[id]
                val (label, color) = when (status?.state.takeIf { connected }) {
                    BotConnectionState.Connected -> "已连接" to palette.statusOk
                    BotConnectionState.LocalReady -> "本地就绪" to palette.statusWarn
                    BotConnectionState.Disconnected -> "未连接" to palette.textSecondary
                    BotConnectionState.Error -> "异常" to palette.statusErr
                    null -> "状态未知" to palette.textSecondary
                }
                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(
                            status?.displayName ?: bots.firstOrNull { it.id == id }?.displayName ?: id,
                            style = MaterialTheme.typography.titleSmall,
                            color = palette.textPrimary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        status?.detail?.takeIf { connected && it.isNotBlank() }?.let {
                            Text(it, style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
                        }
                    }
                    StatusPill(label, color)
                }
            }
        }
    }
}

@Composable
private fun NotificationsCard(
    notificationsEnabled: Boolean,
    onNotificationsChanged: (Boolean) -> Unit,
) {
    val palette = TetherPalette
    TetherCard {
        Row(
            Modifier.fillMaxWidth()
                .heightIn(min = 52.dp)
                .clip(MaterialTheme.shapes.medium)
                .toggleable(
                    value = notificationsEnabled,
                    role = Role.Switch,
                    onValueChange = onNotificationsChanged,
                ),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                Modifier.size(36.dp).background(palette.accentSoft, MaterialTheme.shapes.medium),
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.Default.Notifications, null, Modifier.size(18.dp), tint = palette.accent)
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text("审批与会话完成推送", style = MaterialTheme.typography.titleSmall, color = palette.textPrimary)
                Text(
                    "连接主机时提醒审批、提问和会话结束",
                    style = MaterialTheme.typography.bodySmall,
                    color = palette.textSecondary,
                )
            }
            Switch(
                checked = notificationsEnabled,
                onCheckedChange = null,
                colors = SwitchDefaults.colors(
                    checkedThumbColor = palette.accentFg,
                    checkedTrackColor = palette.accent,
                    uncheckedThumbColor = palette.textSecondary,
                    uncheckedTrackColor = palette.insetBg,
                    uncheckedBorderColor = palette.controlBorder,
                ),
            )
        }
    }
}

@Composable
private fun PermissionQuickCard(
    mode: PermissionMode,
    connected: Boolean,
    onClick: () -> Unit,
) {
    val palette = TetherPalette
    TetherCard(
        Modifier.clickable(role = Role.Button, onClick = onClick),
    ) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 52.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                Modifier.size(36.dp).background(palette.insetBg, MaterialTheme.shapes.medium),
                contentAlignment = Alignment.Center,
            ) {
                PluginIcon("lock-keyhole", palette.textPrimary, Modifier.size(18.dp))
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text("全局默认权限", style = MaterialTheme.typography.titleSmall, color = palette.textPrimary)
                Text(
                    if (connected) "当前主机策略：${mode.displayLabel()}" else "连接主机后可同步调整权限策略",
                    style = MaterialTheme.typography.bodySmall,
                    color = palette.textSecondary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (connected) {
                StatusPill(mode.displayLabel(), palette.accent)
            }
            PluginIcon("chevron-right", palette.textSecondary, Modifier.size(18.dp))
        }
    }
}

@Composable
private fun HostMetric(label: String, value: String, modifier: Modifier, numeric: Boolean = false) {
    val palette = TetherPalette
    Column(
        modifier.fillMaxHeight()
            .background(palette.insetBg, MaterialTheme.shapes.medium)
            .padding(horizontal = 10.dp, vertical = 9.dp),
        verticalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        Text(
            label,
            style = MaterialTheme.typography.labelSmall,
            color = palette.textSecondary,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            value,
            style = if (numeric) MaterialTheme.typography.titleSmall.copy(fontFamily = FontFamily.Monospace)
            else MaterialTheme.typography.titleSmall,
            color = palette.textPrimary,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun AccountQuota(
    account: RunnerAccountInfo,
    runner: RunnerInfo?,
    runnerName: String,
) {
    val palette = TetherPalette
    val runnerColor = if (runner != null) RunnerColor(runner) else RunnerColor(account.runnerId)
    val tint = if (account.state == AccountState.Ok) runnerColor else palette.textSecondary
    val limits = account.limits.map { limit ->
        val consumed = limit.usedPercent ?: limit.used?.let { used ->
            limit.limit?.takeIf { it > 0 }?.let { used / it * 100 }
        }
        val remaining = if (limit.reached) 0.0 else consumed?.let { 100 - it.coerceIn(0.0, 100.0) }
        limit to remaining
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Row(
                Modifier.weight(1f),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                RunnerGlyph(account.runnerId, Modifier.size(18.dp), tint = tint)
                Text(
                    runnerName,
                    Modifier.weight(1f, fill = false),
                    style = MaterialTheme.typography.titleSmall,
                    color = palette.textPrimary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                account.plan?.let {
                    Text(
                        it.label,
                        Modifier.background(palette.insetBg, CircleShape).padding(horizontal = 8.dp, vertical = 2.dp),
                        style = MaterialTheme.typography.labelSmall,
                        color = palette.textSecondary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            limits.firstOrNull()?.second?.let { primaryRemaining ->
                Text(
                    "剩余 ${primaryRemaining.roundToInt()}%",
                    style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                    color = if (limits.first().first.reached) palette.errorText else palette.textPrimary,
                    maxLines = 1,
                )
            }
        }
        if (account.state != AccountState.Ok || account.limits.isEmpty()) {
            val status = when (account.state) {
                AccountState.Ok -> "暂无额度明细"
                AccountState.SignedOut -> "未登录"
                AccountState.Unsupported -> "执行器未提供额度"
                AccountState.Error -> "额度获取失败"
                AccountState.Unknown -> "额度状态未知"
            }
            Text(
                account.message?.takeIf(String::isNotBlank) ?: status,
                style = MaterialTheme.typography.bodySmall,
                color = palette.textSecondary,
            )
        }
        limits.forEachIndexed { index, (limit, remaining) ->
            val reset = limit.resetsAtMs?.let { timestamp ->
                DateUtils.getRelativeTimeSpanString(timestamp, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS)
            }
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (remaining != null) {
                    LinearProgressIndicator(
                        progress = { (remaining / 100).toFloat() },
                        modifier = Modifier.fillMaxWidth().height(6.dp).clip(CircleShape)
                            .semantics { contentDescription = limit.label },
                        color = if (limit.reached) palette.statusErr else runnerColor,
                        trackColor = palette.insetBg,
                        drawStopIndicator = {},
                    )
                }
                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    val caption = listOfNotNull(
                        limit.label.takeIf(String::isNotBlank),
                        reset?.let { "重置 $it" },
                    ).joinToString(" · ")
                    Text(
                        caption,
                        Modifier.weight(1f),
                        style = MaterialTheme.typography.bodySmall,
                        color = palette.textSecondary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (index != 0) {
                        val usageLabel = remaining?.let { "剩余 ${it.roundToInt()}%" } ?: "余量未知"
                        Text(
                            usageLabel,
                            Modifier.padding(start = 8.dp),
                            style = MaterialTheme.typography.labelSmall.copy(fontFamily = FontFamily.Monospace),
                            color = if (limit.reached) palette.errorText else palette.textSecondary,
                            maxLines = 1,
                        )
                    } else if (remaining == null) {
                        Text(
                            "余量未知",
                            Modifier.padding(start = 8.dp),
                            style = MaterialTheme.typography.labelSmall,
                            color = palette.textSecondary,
                            maxLines = 1,
                        )
                    }
                }
            }
        }
    }
}
