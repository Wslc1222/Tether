package xyz.tether.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Switch
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch

@Composable
internal fun SettingsScreen(
    updater: AppUpdater,
    autoCheck: Boolean,
    onAutoCheck: (Boolean) -> Unit,
    customUrl: String?,
    onSource: (String?) -> Unit,
    endpoint: SessionEndpoint,
    appearance: Appearance,
    onAppearanceChanged: (Appearance) -> Unit,
    deviceName: String,
    onDeviceNameChanged: (String) -> Unit,
    reconnectEnabled: Boolean,
    onReconnectChanged: (Boolean) -> Unit,
    onError: (String) -> Unit,
) {
    val connection by endpoint.state.collectAsStateWithLifecycle()
    val hostKey = connection.hostKey
    val connected = connection.phase == ConnectionPhase.CONNECTED
    val permissionMode = connection.sessionState.permissionMode
    val palette = TetherPalette
    val scope = rememberCoroutineScope()
    var readingPermission by remember(hostKey, connected) { mutableStateOf(connected) }
    var updatingPermission by remember(hostKey) { mutableStateOf(false) }
    var nameDraft by rememberSaveable { mutableStateOf<String?>(null) }

    LaunchedEffect(endpoint, hostKey, connected) {
        if (connected) {
            try {
                remoteAction(onError) { endpoint.getPermissionMode(expectedHostKey = hostKey) }
            } finally {
                readingPermission = false
            }
        }
    }

    val appearanceCard: @Composable () -> Unit = {
        TetherCard {
            Text("外观模式", style = MaterialTheme.typography.titleMedium)
            Row(Modifier.fillMaxWidth().selectableGroup().padding(top = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Appearance.entries.forEach { mode ->
                    TetherFilterChip(appearance == mode, mode.label, { onAppearanceChanged(mode) }, Modifier.weight(1f))
                }
            }
        }
    }

    val permissionCard: @Composable () -> Unit = {
        TetherCard {
            Text("全局默认权限", style = MaterialTheme.typography.titleMedium, color = palette.textPrimary)
            Text(
                when {
                    !connected -> "连接 Mac 主机后同步全局默认权限"
                    readingPermission -> "正在从 Mac 主机读取权限模式…"
                    updatingPermission -> "正在同步保存到 Mac 主机…"
                    else -> "同步到当前 Mac 主机，应用于新发起的执行器请求"
                },
                Modifier.padding(top = 4.dp),
                style = MaterialTheme.typography.bodySmall,
                color = palette.textSecondary,
            )
            BoxWithConstraints(Modifier.fillMaxWidth().padding(top = 12.dp)) {
                val columns = if (maxWidth < 460.dp) 2 else 4
                Column(Modifier.selectableGroup(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    PermissionMode.entries.chunked(columns).forEach { modes ->
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            modes.forEach { mode ->
                                TetherFilterChip(
                                    selected = hostKey != null && permissionMode == mode,
                                    enabled = connected && !readingPermission && !updatingPermission,
                                    label = mode.displayLabel,
                                    modifier = Modifier.weight(1f),
                                    onClick = {
                                        if (mode == permissionMode || readingPermission || updatingPermission) return@TetherFilterChip
                                        updatingPermission = true
                                        scope.launch {
                                            try {
                                                remoteAction(onError) { endpoint.setPermissionMode(mode, expectedHostKey = hostKey) }
                                            } finally {
                                                updatingPermission = false
                                            }
                                        }
                                    },
                                )
                            }
                        }
                    }
                }
            }
        }
    }

    val deviceNameCard: @Composable () -> Unit = {
        TetherCard {
            Row(
                Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(12.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text("本机设备名", style = MaterialTheme.typography.titleMedium, color = palette.textPrimary)
                    Text(
                        deviceName,
                        style = MaterialTheme.typography.bodyMedium,
                        color = palette.textSecondary,
                    )
                }
                ActionPill("修改", icon = "pencil") { nameDraft = deviceName }
            }
        }
    }

    val reconnectCard: @Composable () -> Unit = {
        TetherCard {
            Text("断线重连策略", style = MaterialTheme.typography.titleMedium, color = palette.textPrimary)
            Row(Modifier.fillMaxWidth().selectableGroup().padding(top = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                TetherFilterChip(reconnectEnabled, "自动退避重连", { onReconnectChanged(true) }, Modifier.weight(1f))
                TetherFilterChip(!reconnectEnabled, "手动重连", { onReconnectChanged(false) }, Modifier.weight(1f))
            }
            Text(
                if (reconnectEnabled) "优先局域网直连，中继断开后自动重试"
                else "连接中断后，可在「主机」页重新连接",
                Modifier.padding(top = 8.dp),
                style = MaterialTheme.typography.bodySmall,
                color = palette.textSecondary,
            )
        }
    }

    UpdateCard(updater, autoCheck, onAutoCheck, customUrl, onSource, onError)
    permissionCard()
    appearanceCard()
    reconnectCard()
    deviceNameCard()

    nameDraft?.let { draft ->
        val name = draft.trim()
        val invalid = name.encodeToByteArray().size > 256 || name.any(Char::isISOControl)
        AlertDialog(
            onDismissRequest = { nameDraft = null },
            containerColor = palette.surfaceBg,
            titleContentColor = palette.textPrimary,
            textContentColor = palette.textBody,
            title = { Text("修改本机设备名") },
            text = {
                OutlinedTextField(
                    value = draft,
                    onValueChange = { nameDraft = it },
                    modifier = Modifier.fillMaxWidth(),
                    label = { Text("设备名") },
                    supportingText = {
                        Text(
                            if (invalid) "设备名最多 256 字节，且不能含控制字符" else "新配对时，桌面端会显示此名称",
                            color = if (invalid) palette.errorText else palette.textSecondary,
                        )
                    },
                    isError = invalid,
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = palette.button,
                        unfocusedBorderColor = palette.controlBorder,
                        focusedLabelColor = palette.button,
                        unfocusedLabelColor = palette.textSecondary,
                        errorBorderColor = palette.statusErr,
                        errorLabelColor = palette.errorText,
                        focusedTextColor = palette.textPrimary,
                        unfocusedTextColor = palette.textPrimary,
                        cursorColor = palette.button,
                    ),
                )
            },
            confirmButton = {
                ActionPill("保存", background = palette.button, foreground = palette.accentFg,
                    enabled = name.isNotEmpty() && !invalid, minHeight = 44.dp) {
                    onDeviceNameChanged(name)
                    nameDraft = null
                }
            },
            dismissButton = { ActionPill("取消", minHeight = 44.dp) { nameDraft = null } },
        )
    }
}

@Composable
internal fun TetherFilterChip(
    selected: Boolean,
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
) {
    val palette = TetherPalette
    Box(modifier.clip(CircleShape).background(if (selected) palette.button else palette.insetBg)
        .selectable(selected, enabled, Role.RadioButton, onClick)
        .heightIn(min = 42.dp).padding(horizontal = 14.dp, vertical = 8.dp),
        contentAlignment = Alignment.Center) {
        Text(label, color = when {
            selected -> palette.accentFg
            enabled -> palette.textPrimary
            else -> palette.textMuted
        }, textAlign = TextAlign.Center, style = MaterialTheme.typography.labelMedium,
            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium)
    }
}

@Composable
private fun UpdateCard(
    updater: AppUpdater,
    autoCheck: Boolean,
    onAutoCheck: (Boolean) -> Unit,
    customUrl: String?,
    onSource: (String?) -> Unit,
    onError: (String) -> Unit,
) {
    val state by updater.state.collectAsStateWithLifecycle()
    val context = LocalContext.current
    val palette = TetherPalette
    var sourceDraft by rememberSaveable { mutableStateOf<String?>(null) }
    val current = state
    val summary = when (current) {
        UpdateState.Idle -> "尚未检查更新"
        UpdateState.Checking -> "正在检查更新…"
        UpdateState.Current -> "已是最新版本"
        is UpdateState.Failed -> current.message
        is UpdateState.Available -> current.error ?: "发现新版本"
        is UpdateState.Downloading -> if (current.percent == 100) "正在验证安装包…" else "正在下载 ${current.percent}%"
        is UpdateState.Verifying -> "正在复核安装包…"
        is UpdateState.Ready -> if (current.permitted) "安装包已验证" else "请在系统设置中允许 Tether 安装未知应用"
    }

    fun install(ready: UpdateState.Ready) {
        updater.install(ready) { file ->
            runCatching { context.openUpdateInstaller(file) }
                .onFailure { onError("无法打开系统安装器或权限设置") }
        }
    }
    LaunchedEffect(current) {
        if (current is UpdateState.Ready && current.launch) install(current)
    }

    TetherCard {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("应用更新与版本", style = MaterialTheme.typography.titleMedium, color = palette.textPrimary)
                if (current.manifest != null) StatusDot(palette.online)
            }
            Text("Tether Android ${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})",
                style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace))
            Text(summary, style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
            current.manifest?.let { update ->
                Text("${update.versionName} (${update.versionCode}) · ${android.text.format.Formatter.formatFileSize(context, update.fileSize)}",
                    style = MaterialTheme.typography.titleSmall)
                if (update.notes.isNotBlank()) Text(update.notes, style = MaterialTheme.typography.bodyMedium)
            }
            when (current) {
                is UpdateState.Downloading -> {
                    LinearProgressIndicator(progress = { current.percent / 100f }, modifier = Modifier.fillMaxWidth())
                    ActionPill("取消") { updater.cancel() }
                }
                is UpdateState.Ready -> ActionPill(when {
                    !current.permitted -> "允许安装未知应用"
                    current.opened -> "重新打开安装器"
                    else -> "安装更新"
                }, background = palette.button, foreground = palette.accentFg) { install(current) }
                is UpdateState.Available -> ActionPill("下载并安装", background = palette.button,
                    foreground = palette.accentFg) { updater.download() }
                else -> Unit
            }
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text("启动时自动检查更新", Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                Switch(checked = autoCheck, onCheckedChange = onAutoCheck)
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                ActionPill("检查更新", enabled = current !is UpdateState.Downloading &&
                    current !is UpdateState.Verifying && current != UpdateState.Checking) { updater.check() }
                ActionPill(if (customUrl == null) "自定义更新源" else "修改更新源") {
                    sourceDraft = customUrl ?: DEFAULT_UPDATE_URL.orEmpty()
                }
            }
        }
    }
    sourceDraft?.let { draft ->
        val url = draft.trim()
        val valid = remember(url) { runCatching { updateUrl(url, allowLocalHttp = true) }.isSuccess }
        AlertDialog(
            onDismissRequest = { sourceDraft = null },
            title = { Text("自定义更新源") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    OutlinedTextField(draft, { sourceDraft = it }, Modifier.fillMaxWidth(),
                        label = { Text("更新清单地址") }, isError = draft.isNotEmpty() && !valid, maxLines = 4,
                        placeholder = { Text("https://updates.example.com/apps/tether-android/update.json") },
                        supportingText = { Text("请使用 HTTPS，仅本机回环地址支持 HTTP。切换后将清除已下载的更新。") })
                    ActionPill(if (DEFAULT_UPDATE_URL == null) "清除自定义源" else "恢复默认") {
                        onSource(null)
                        sourceDraft = null
                    }
                }
            },
            confirmButton = {
                ActionPill("保存", enabled = valid) {
                    onSource(url.takeUnless { it == DEFAULT_UPDATE_URL })
                    sourceDraft = null
                }
            },
            dismissButton = { ActionPill("取消") { sourceDraft = null } },
        )
    }
}
