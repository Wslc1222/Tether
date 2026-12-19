package xyz.tether.mobile

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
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
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch

internal fun PermissionMode.displayLabel(): String = when (this) {
    PermissionMode.CliDefault -> "跟随 CLI 原生"
    PermissionMode.ReadOnly -> "只读"
    PermissionMode.AutoExecute -> "自动执行"
    PermissionMode.FullAccess -> "完全访问"
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun SettingsScreen(
    endpoint: SessionEndpoint,
    appearance: Appearance,
    onAppearanceChanged: (Appearance) -> Unit,
    deviceName: String,
    onDeviceNameChanged: (String) -> Unit,
    reconnectEnabled: Boolean,
    onReconnectChanged: (Boolean) -> Unit,
    onError: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val connection by endpoint.state.collectAsStateWithLifecycle()
    val hostKey = connection.hostKey
    val connected = connection.phase == ConnectionPhase.CONNECTED
    val permissionMode = connection.sessionState.permissionMode
    val palette = TetherPalette
    val windowClass = LocalWindowClass.current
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
            Text("外观模式", style = MaterialTheme.typography.titleMedium, color = palette.textPrimary)
            FlowRow(
                modifier = Modifier.padding(top = 10.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Appearance.entries.forEach { mode ->
                    TetherFilterChip(
                        selected = appearance == mode,
                        label = mode.label,
                        onClick = { onAppearanceChanged(mode) },
                    )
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
            FlowRow(
                modifier = Modifier.padding(top = 10.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                PermissionMode.entries.forEach { mode ->
                    TetherFilterChip(
                        selected = hostKey != null && permissionMode == mode,
                        enabled = connected && !readingPermission && !updatingPermission,
                        label = mode.displayLabel(),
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
                OutlinedButton(
                    onClick = { nameDraft = deviceName },
                    modifier = Modifier.heightIn(min = 48.dp),
                    shape = CircleShape,
                    border = BorderStroke(1.dp, palette.controlBorder),
                    colors = ButtonDefaults.outlinedButtonColors(contentColor = palette.textPrimary),
                ) {
                    Text("修改")
                }
            }
        }
    }

    val reconnectCard: @Composable () -> Unit = {
        TetherCard {
            Text("断线重连策略", style = MaterialTheme.typography.titleMedium, color = palette.textPrimary)
            FlowRow(
                modifier = Modifier.padding(top = 10.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                TetherFilterChip(
                    selected = reconnectEnabled,
                    label = "自动退避重连",
                    onClick = { onReconnectChanged(true) },
                )
                TetherFilterChip(
                    selected = !reconnectEnabled,
                    label = "手动重连",
                    onClick = { onReconnectChanged(false) },
                )
            }
            Text(
                if (reconnectEnabled) "中继连接中断后自动重试，失败时逐步延长间隔"
                else "中继连接中断后，可在「主机」页重新连接",
                Modifier.padding(top = 8.dp),
                style = MaterialTheme.typography.bodySmall,
                color = palette.textSecondary,
            )
        }
    }

    val versionCard: @Composable () -> Unit = {
        TetherCard {
            Text("版本", style = MaterialTheme.typography.titleMedium, color = palette.textPrimary)
            Text(
                "Tether Android ${BuildConfig.VERSION_NAME}",
                Modifier.padding(top = 6.dp),
                style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                color = palette.textPrimary,
            )
            Text(
                "移动端中继协议 v1",
                Modifier.padding(top = 2.dp),
                style = MaterialTheme.typography.bodySmall,
                color = palette.textSecondary,
            )
        }
    }

    if (windowClass == TetherWindowClass.Expanded) {
        Box(modifier.fillMaxSize().background(palette.canvasBg)) {
            AdaptivePageContainer(maxWidth = 1040.dp) {
                Row(
                    Modifier.fillMaxSize()
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = 24.dp, vertical = 16.dp),
                    horizontalArrangement = Arrangement.spacedBy(16.dp),
                    verticalAlignment = Alignment.Top,
                ) {
                    Column(
                        Modifier.weight(1f),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        SectionLabel("外观与设备")
                        appearanceCard()
                        deviceNameCard()
                        SectionLabel("关于", Modifier.padding(top = 4.dp))
                        versionCard()
                    }
                    Column(
                        Modifier.weight(1f),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        SectionLabel("主机与连接")
                        permissionCard()
                        reconnectCard()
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
                    item(key = "appearance") { appearanceCard() }
                    item(key = "permission") { permissionCard() }
                    item(key = "device") { deviceNameCard() }
                    item(key = "reconnect") { reconnectCard() }
                    item(key = "version") { versionCard() }
                }
            }
        }
    }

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
                        focusedBorderColor = palette.accent,
                        unfocusedBorderColor = palette.controlBorder,
                        focusedLabelColor = palette.accent,
                        unfocusedLabelColor = palette.textSecondary,
                        errorBorderColor = palette.statusErr,
                        errorLabelColor = palette.errorText,
                        focusedTextColor = palette.textPrimary,
                        unfocusedTextColor = palette.textPrimary,
                        cursorColor = palette.accent,
                    ),
                )
            },
            confirmButton = {
                TextButton(
                    modifier = Modifier.heightIn(min = 48.dp),
                    enabled = name.isNotEmpty() && !invalid,
                    onClick = {
                        onDeviceNameChanged(name)
                        nameDraft = null
                    },
                ) { Text("保存", color = if (name.isNotEmpty() && !invalid) palette.accent else palette.textMuted) }
            },
            dismissButton = {
                TextButton(
                    modifier = Modifier.heightIn(min = 48.dp),
                    onClick = { nameDraft = null },
                ) { Text("取消", color = palette.textSecondary) }
            },
        )
    }
}

@Composable
private fun SectionLabel(text: String, modifier: Modifier = Modifier) {
    Text(
        text,
        modifier = modifier.padding(start = 4.dp),
        style = MaterialTheme.typography.titleSmall,
        color = TetherPalette.textSecondary,
    )
}

@Composable
private fun TetherFilterChip(
    selected: Boolean,
    label: String,
    onClick: () -> Unit,
    enabled: Boolean = true,
) {
    val palette = TetherPalette
    FilterChip(
        selected = selected,
        enabled = enabled,
        onClick = onClick,
        modifier = Modifier.heightIn(min = 48.dp),
        shape = CircleShape,
        leadingIcon = if (selected) {
            {
                PluginIcon(
                    "check",
                    tint = if (enabled) palette.accent else palette.textMuted,
                    modifier = Modifier.size(16.dp),
                )
            }
        } else null,
        label = { Text(label, style = MaterialTheme.typography.labelLarge) },
        colors = FilterChipDefaults.filterChipColors(
            containerColor = palette.insetBg,
            labelColor = palette.textBody,
            selectedContainerColor = palette.accentSoft,
            selectedLabelColor = palette.accent,
            selectedLeadingIconColor = palette.accent,
            disabledContainerColor = palette.insetBg.copy(alpha = 0.6f),
            disabledLabelColor = palette.textMuted,
            disabledSelectedContainerColor = palette.accentSoft.copy(alpha = 0.5f),
            disabledLeadingIconColor = palette.textMuted,
        ),
        border = FilterChipDefaults.filterChipBorder(
            enabled = enabled,
            selected = selected,
            borderColor = palette.controlBorder,
            selectedBorderColor = palette.accent.copy(alpha = 0.65f),
            disabledBorderColor = palette.hairline,
            disabledSelectedBorderColor = palette.accent.copy(alpha = 0.3f),
        ),
    )
}
