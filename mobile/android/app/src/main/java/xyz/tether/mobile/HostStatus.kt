package xyz.tether.mobile

import android.text.format.DateUtils
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Switch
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
import androidx.compose.ui.graphics.Color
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
) {
    val connection by endpoint.state.collectAsStateWithLifecycle()
    val state = connection.sessionState
    val host = connection.hostInfo
    val connected = connection.phase == ConnectionPhase.CONNECTED
    val palette = TetherPalette
    val scope = rememberCoroutineScope()
    var refreshing by remember(connection.hostKey) { mutableStateOf(false) }
    val runnerNames = state.runners.associate { it.id to it.displayName }
    val brainStatuses = state.brainStatuses.associateBy { it.brainId }
    val brainIds = (state.brains.map { it.id } + brainStatuses.keys).distinct()

    LazyColumn(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        item {
            Row(
                Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text("主机与状态", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
                OutlinedButton(onClick = onPickHost, shape = CircleShape) {
                    PanelGlyph(PanelIcon.Mac, palette.textSecondary, Modifier.size(14.dp))
                    Text("切换主机", Modifier.padding(start = 6.dp))
                }
            }
        }
        item {
            TetherCard {
                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(host?.hostName ?: "未选择主机", style = MaterialTheme.typography.titleMedium)
                        if (host != null) {
                            val details = listOf(
                                host.osVersion,
                                host.tetherVersion.takeIf(String::isNotBlank)?.let { "Tether $it" }.orEmpty(),
                            ).filter(String::isNotBlank).joinToString(" · ")
                            if (details.isNotEmpty()) {
                                Text(details, style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
                            }
                        }
                    }
                    val (label, color) = when (connection.phase) {
                        ConnectionPhase.CONNECTED -> "已连接" to palette.statusOk
                        ConnectionPhase.CONNECTING -> "连接中" to palette.accent
                        ConnectionPhase.AUTHENTICATING -> "认证中" to palette.accent
                        ConnectionPhase.RECONNECTING -> "重连中" to palette.statusWarn
                        ConnectionPhase.HOST_OFFLINE -> "主机离线" to palette.textSecondary
                        ConnectionPhase.ERROR -> "连接失败" to palette.statusErr
                        ConnectionPhase.DISCONNECTED -> "未连接" to palette.textSecondary
                    }
                    StatusPill(label, color)
                }
                Spacer(Modifier.height(10.dp))
                Row(
                    Modifier.fillMaxWidth().height(IntrinsicSize.Min),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    HostMetric("隧道延迟", connection.rttMs?.let { "$it ms" } ?: "—", Modifier.weight(1f), numeric = true)
                    HostMetric("待回复", if (connected) "${state.pendingCount} 个" else "—", Modifier.weight(1f), numeric = true)
                    HostMetric("传输通道", host?.transport?.ifBlank { "—" } ?: "—", Modifier.weight(1f))
                }
                connection.error?.let {
                    Text(it, Modifier.padding(top = 8.dp), style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
                }
                if (connection.phase == ConnectionPhase.ERROR && onReconnect != null) {
                    TextButton(onClick = onReconnect) { Text("重新连接") }
                }
            }
        }
        item {
            Row(
                Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text("执行器与账号额度", style = MaterialTheme.typography.titleSmall, color = palette.textSecondary)
                IconButton(
                    enabled = connected && !refreshing,
                    onClick = {
                        if (refreshing) return@IconButton
                        refreshing = true
                        val hostKey = connection.hostKey
                        scope.launch {
                            try {
                                remoteAction(onError) { endpoint.refreshAccounts(expectedHostKey = hostKey) }
                            } finally {
                                refreshing = false
                            }
                        }
                    },
                ) {
                    if (refreshing) {
                        CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                    } else {
                        Icon(Icons.Default.Refresh, "刷新账号额度", Modifier.size(20.dp))
                    }
                }
            }
            TetherCard {
                if (state.accounts.isEmpty()) {
                    Text(
                        if (connected) "主机暂无账号额度数据" else "连接主机后查看账号额度",
                        style = MaterialTheme.typography.bodyMedium,
                        color = palette.textSecondary,
                    )
                }
                state.accounts.forEachIndexed { index, account ->
                    if (index != 0) HorizontalDivider(Modifier.padding(vertical = 10.dp))
                    AccountQuota(account, runnerNames[account.runnerId] ?: account.runnerId)
                }
            }
        }
        item {
            Text(
                "桌面端大脑桥接",
                Modifier.padding(bottom = 10.dp),
                style = MaterialTheme.typography.titleSmall,
                color = palette.textSecondary,
            )
            TetherCard {
                if (brainIds.isEmpty()) {
                    Text(
                        if (connected) "主机暂无大脑桥接" else "连接主机后查看桥接状态",
                        style = MaterialTheme.typography.bodyMedium,
                        color = palette.textSecondary,
                    )
                }
                brainIds.forEachIndexed { index, id ->
                    if (index != 0) HorizontalDivider(Modifier.padding(vertical = 10.dp))
                    val status = brainStatuses[id]
                    val (label, color) = when (status?.state.takeIf { connected }) {
                        BrainConnectionState.Connected -> "已连接" to palette.statusOk
                        BrainConnectionState.LocalReady -> "本地就绪" to palette.statusWarn
                        BrainConnectionState.Disconnected -> "未连接" to palette.textSecondary
                        BrainConnectionState.Error -> "异常" to palette.statusErr
                        null -> "状态未知" to palette.textSecondary
                    }
                    Row(
                        Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                status?.displayName ?: state.brains.firstOrNull { it.id == id }?.displayName ?: id,
                                style = MaterialTheme.typography.titleSmall,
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
        item {
            TetherCard {
                Row(
                    Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(
                        value = notificationsEnabled,
                        role = Role.Switch,
                        onValueChange = onNotificationsChanged,
                    ),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(Icons.Default.Notifications, null, Modifier.size(18.dp), tint = palette.accent)
                    Column(Modifier.weight(1f)) {
                        Text("审批与会话完成推送", style = MaterialTheme.typography.titleSmall)
                        Text(
                            "连接主机时提醒审批、提问和会话结束",
                            style = MaterialTheme.typography.bodySmall,
                            color = palette.textSecondary,
                        )
                    }
                    Switch(checked = notificationsEnabled, onCheckedChange = null)
                }
            }
        }
    }
}

@Composable
private fun HostMetric(label: String, value: String, modifier: Modifier, numeric: Boolean = false) {
    Column(
        modifier.fillMaxHeight().background(TetherPalette.insetBg, MaterialTheme.shapes.small)
            .padding(horizontal = 9.dp, vertical = 7.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Text(label, style = MaterialTheme.typography.labelSmall, color = TetherPalette.textSecondary)
        Text(
            value,
            style = if (numeric) MaterialTheme.typography.titleSmall.copy(fontFamily = FontFamily.Monospace)
                else MaterialTheme.typography.titleSmall,
        )
    }
}

@Composable
private fun AccountQuota(account: RunnerAccountInfo, runnerName: String) {
    val palette = TetherPalette
    val runnerColor = RunnerColor(account.runnerId)
    val limits = account.limits.map { limit ->
        val consumed = limit.usedPercent ?: limit.used?.let { used ->
            limit.limit?.takeIf { it > 0 }?.let { used / it * 100 }
        }
        val remaining = if (limit.reached) 0.0 else consumed?.let { 100 - it.coerceIn(0.0, 100.0) }
        limit to remaining
    }
    val primaryRemaining = limits.firstOrNull()?.second
    Column(verticalArrangement = Arrangement.spacedBy(5.dp)) {
        Row(
            Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(7.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Row(
                Modifier.weight(1f),
                horizontalArrangement = Arrangement.spacedBy(7.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                StatusDot(if (account.state == AccountState.Ok) runnerColor else palette.textSecondary)
                Text(
                    runnerName,
                    Modifier.weight(1f, fill = false),
                    style = MaterialTheme.typography.titleSmall,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                account.plan?.let {
                    Text(
                        it.label,
                        style = MaterialTheme.typography.labelMedium,
                        color = palette.textSecondary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            if (primaryRemaining != null) {
                Text(
                    "剩余 ${primaryRemaining.roundToInt()}%",
                    style = MaterialTheme.typography.labelMedium,
                    color = palette.textSecondary,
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
            val usageLabel = when {
                remaining == null -> "余量未知"
                index != 0 -> "剩余 ${remaining.roundToInt()}%"
                else -> null
            }
            val reset = limit.resetsAtMs?.let { timestamp ->
                DateUtils.getRelativeTimeSpanString(timestamp, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS)
            }
            val details = listOfNotNull(limit.label.takeIf(String::isNotBlank), usageLabel, reset?.let { "重置时间 ${it}" })
                .joinToString(" · ")
            if (index == 0 && remaining != null) {
                LinearProgressIndicator(
                    progress = { (remaining / 100).toFloat() },
                    modifier = Modifier.fillMaxWidth().height(6.dp).semantics { contentDescription = limit.label },
                    color = if (limit.reached) palette.statusErr else runnerColor,
                    trackColor = palette.insetBg,
                    drawStopIndicator = {},
                )
            }
            Text(details, style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
        }
    }
}
