package xyz.tether.mobile

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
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
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch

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

    LazyColumn(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        item {
            Row(Modifier.heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("设置", style = MaterialTheme.typography.titleLarge)
            }
        }
        item {
            TetherCard {
                Text("外观模式", style = MaterialTheme.typography.titleMedium)
                FlowRow(
                    modifier = Modifier.padding(top = 4.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Appearance.entries.forEach { mode ->
                        FilterChip(
                            selected = appearance == mode,
                            onClick = { onAppearanceChanged(mode) },
                            label = { Text(mode.label) },
                            shape = CircleShape,
                        )
                    }
                }
            }
        }
        item {
            TetherCard {
                Text("全局默认权限", style = MaterialTheme.typography.titleMedium)
                Text(
                    when {
                        !connected -> "连接主机后同步权限模式"
                        readingPermission -> "正在读取主机权限模式…"
                        updatingPermission -> "正在保存到主机…"
                        else -> "应用于当前主机上新发起的执行器请求"
                    },
                    Modifier.padding(top = 4.dp),
                    style = MaterialTheme.typography.bodySmall,
                    color = palette.textSecondary,
                )
                FlowRow(
                    modifier = Modifier.padding(top = 4.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    PermissionMode.entries.forEach { mode ->
                        FilterChip(
                            selected = hostKey != null && permissionMode == mode,
                            enabled = connected && !readingPermission && !updatingPermission,
                            onClick = {
                                if (mode == permissionMode || readingPermission || updatingPermission) return@FilterChip
                                updatingPermission = true
                                scope.launch {
                                    try {
                                        remoteAction(onError) { endpoint.setPermissionMode(mode, expectedHostKey = hostKey) }
                                    } finally {
                                        updatingPermission = false
                                    }
                                }
                            },
                            label = {
                                Text(
                                    when (mode) {
                                        PermissionMode.CliDefault -> "跟随 CLI 原生"
                                        PermissionMode.ReadOnly -> "只读"
                                        PermissionMode.AutoExecute -> "自动执行"
                                    },
                                )
                            },
                            shape = CircleShape,
                        )
                    }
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
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text("本机设备名", style = MaterialTheme.typography.titleMedium)
                        Text(deviceName, style = MaterialTheme.typography.bodyMedium, color = palette.textSecondary)
                    }
                    TextButton(onClick = { nameDraft = deviceName }) { Text("修改") }
                }
            }
        }
        item {
            TetherCard {
                Text("断线重连策略", style = MaterialTheme.typography.titleMedium)
                FlowRow(
                    modifier = Modifier.padding(top = 4.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    FilterChip(
                        selected = reconnectEnabled,
                        onClick = { onReconnectChanged(true) },
                        label = { Text("自动退避重连") },
                        shape = CircleShape,
                    )
                    FilterChip(
                        selected = !reconnectEnabled,
                        onClick = { onReconnectChanged(false) },
                        label = { Text("手动重连") },
                        shape = CircleShape,
                    )
                }
                Text(
                    if (reconnectEnabled) "中继连接中断后自动重试，失败时逐步延长间隔"
                    else "中继连接中断后，可在「主机」页重新连接",
                    style = MaterialTheme.typography.bodySmall,
                    color = palette.textSecondary,
                )
            }
        }
        item {
            TetherCard {
                Text("版本", style = MaterialTheme.typography.titleMedium)
                Text("Tether Android ${BuildConfig.VERSION_NAME}", Modifier.padding(top = 4.dp), style = MaterialTheme.typography.bodyMedium)
                Text("移动端中继协议 v1", style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
            }
        }
    }

    nameDraft?.let { draft ->
        val name = draft.trim()
        val invalid = name.encodeToByteArray().size > 256 || name.any(Char::isISOControl)
        AlertDialog(
            onDismissRequest = { nameDraft = null },
            title = { Text("修改本机设备名") },
            text = {
                OutlinedTextField(
                    value = draft,
                    onValueChange = { nameDraft = it },
                    modifier = Modifier.fillMaxWidth(),
                    label = { Text("设备名") },
                    supportingText = {
                        Text(if (invalid) "设备名最多 256 字节，且不能含控制字符" else "新配对时，桌面端会显示此名称")
                    },
                    isError = invalid,
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                )
            },
            confirmButton = {
                TextButton(
                    enabled = name.isNotEmpty() && !invalid,
                    onClick = {
                        onDeviceNameChanged(name)
                        nameDraft = null
                    },
                ) { Text("保存") }
            },
            dismissButton = { TextButton(onClick = { nameDraft = null }) { Text("取消") } },
        )
    }
}
