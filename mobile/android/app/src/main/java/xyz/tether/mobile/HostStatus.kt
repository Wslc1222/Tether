package xyz.tether.mobile

import android.text.format.DateUtils
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlin.math.roundToInt
import kotlinx.coroutines.launch

internal val ConnectionPhase.canReconnect: Boolean
    get() = this == ConnectionPhase.ERROR || this == ConnectionPhase.DISCONNECTED || this == ConnectionPhase.HOST_OFFLINE

@Composable
internal fun HostStatusScreen(
    endpoint: SessionEndpoint,
    notificationsEnabled: Boolean,
    onNotificationsChanged: (Boolean) -> Unit,
    onError: (String) -> Unit,
    modifier: Modifier = Modifier,
    hosts: List<SavedHost>,
    statuses: Map<String, HostStatus>,
    connect: (SavedHost) -> Unit,
    pair: () -> Unit,
    toggleAppearance: () -> Unit,
    settings: @Composable () -> Unit,
) {
    val connection by endpoint.state.collectAsStateWithLifecycle()
    val state = connection.sessionState
    val connected = connection.phase == ConnectionPhase.CONNECTED
    val palette = TetherPalette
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

    AdaptivePageContainer(modifier) {
        Column(Modifier.fillMaxSize().padding(top = 12.dp)) {
            ConversationHeader("主机", null, 0) {
                TouchIconButton(toggleAppearance) {
                    Box(Modifier.size(38.dp).background(palette.surfaceBg, CircleShape), contentAlignment = Alignment.Center) {
                        PluginIcon(if (palette.dark) "sun" else "moon", palette.textPrimary, Modifier.size(19.dp),
                            if (palette.dark) "切换浅色" else "切换深色")
                    }
                }
            }
            Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState())
                .padding(18.dp, 14.dp).padding(bottom = LocalFloatingDockInset.current),
                verticalArrangement = Arrangement.spacedBy(14.dp)) {
                Text("我的设备", style = MaterialTheme.typography.titleLarge)
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    hosts.forEach { saved ->
                        val current = saved.key == connection.hostKey
                        val status = statuses[saved.key]
                        val online = if (current) connected else status?.online == true
                        val info = if (current) connection.hostInfo ?: saved.hostInfo else saved.hostInfo
                        val transport = if (current) info.transport else status?.transport
                        val latency = if (current) connection.rttMs else status?.rttMs
                        val phase = if (current) when (connection.phase) {
                            ConnectionPhase.CONNECTED -> "已连接"
                            ConnectionPhase.CONNECTING -> "连接中"
                            ConnectionPhase.AUTHENTICATING -> "认证中"
                            ConnectionPhase.RECONNECTING -> "重连中"
                            ConnectionPhase.HOST_OFFLINE -> "主机离线"
                            ConnectionPhase.ERROR -> "连接失败"
                            ConnectionPhase.DISCONNECTED -> "未连接"
                        } else when (status?.online) {
                            true -> "在线"
                            false -> "离线"
                            null -> "未连接"
                        }
                        val detail = if (online) listOfNotNull(
                            phase, transport?.takeIf(String::isNotBlank), latency?.let { "$it ms" },
                        ).joinToString(" · ") else phase
                        TetherCard(radius = 16.dp, padding = PaddingValues(16.dp, 10.dp)) {
                            Row(Modifier.fillMaxWidth().heightIn(min = 40.dp), verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                if (online) BreathingDot(palette.online) else StatusDot(palette.textMuted)
                                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                    Text(shortHostName(info.hostName), style = MaterialTheme.typography.titleSmall,
                                        fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
                                    if (current) {
                                        val version = listOfNotNull(info.osVersion.takeIf(String::isNotBlank),
                                            info.tetherVersion.takeIf(String::isNotBlank)?.let { "Tether $it" }
                                        ).joinToString(" · ")
                                        if (version.isNotEmpty()) Text(version, style = MaterialTheme.typography.bodySmall,
                                            color = palette.textSecondary)
                                    }
                                    Text(detail, style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
                                }
                                when {
                                    !current -> ActionPill("切换") { connect(saved) }
                                    connection.phase.canReconnect -> ActionPill("重连", icon = "refresh-cw") { connect(saved) }
                                    else -> Row(Modifier.background(palette.button, CircleShape).padding(10.dp, 7.dp),
                                        horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
                                        if (connected) PluginIcon("check", palette.accentFg, Modifier.size(15.dp))
                                        Text("当前主机", style = MaterialTheme.typography.labelMedium, color = palette.accentFg)
                                    }
                                }
                            }
                            if (current && connected && state.pendingCount > 0) {
                                StatusPill("${state.pendingCount} 个会话待处理", palette.warnText, Modifier.padding(top = 6.dp))
                            }
                            if (current) connection.error?.let { error ->
                                Text(error, Modifier.padding(top = 6.dp), color = palette.errorText,
                                    style = MaterialTheme.typography.bodySmall)
                            }
                        }
                    }
                    ActionPill("扫码 / 局域网配对新主机", Modifier.fillMaxWidth(), "qr-code",
                        palette.button, palette.accentFg, minHeight = 48.dp, onClick = pair)
                }
                AccountsQuotaCard(state.accounts, runnerById, connected, refreshing, ::refreshAccounts)
                settings()
                BotBridgeCard(botIds, state.bots, botStatuses, connected)
                NotificationsCard(notificationsEnabled, onNotificationsChanged)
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
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text("剩余额度", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
            TouchIconButton(onClick = onRefresh, enabled = connected && !refreshing) {
                if (refreshing) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = palette.mint)
                else Icon(Icons.Default.Refresh, "刷新账号额度", Modifier.size(19.dp), palette.textSecondary)
            }
        }
        if (accounts.isEmpty()) TetherCard {
            Text(if (connected) "主机暂无账号额度数据" else "连接主机后查看账号额度",
                style = MaterialTheme.typography.bodyMedium, color = palette.textSecondary)
        }
        accounts.forEach { account ->
            val runner = runnerById[account.runnerId]
            TetherCard { AccountQuota(account, runner, runner?.displayName ?: account.runnerId) }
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
                Modifier.size(36.dp).background(palette.insetBg, MaterialTheme.shapes.medium),
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.Default.Notifications, null, Modifier.size(18.dp), tint = palette.button)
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
                    checkedTrackColor = palette.button,
                    uncheckedThumbColor = palette.textSecondary,
                    uncheckedTrackColor = palette.insetBg,
                    uncheckedBorderColor = palette.controlBorder,
                ),
            )
        }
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
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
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
                    "${primaryRemaining.roundToInt()}%",
                    style = MaterialTheme.typography.titleLarge,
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
            Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                if (remaining != null) {
                    LinearProgressIndicator(
                        progress = { (remaining / 100).toFloat() },
                        modifier = Modifier.fillMaxWidth().height(if (index == 0) 5.dp else 3.dp).clip(CircleShape)
                            .semantics { contentDescription = limit.label },
                        color = when {
                            limit.reached -> palette.statusErr
                            index == 0 -> if (runner?.brand == null) palette.online else runnerColor
                            else -> runnerColor.copy(alpha = 0.56f)
                        },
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
