package xyz.tether.mobile

import android.Manifest
import android.content.ClipboardManager
import android.content.pm.PackageManager
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

private enum class PairMode { Paste, Manual, Scan }

@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
internal fun HostPicker(
    endpoint: RelayMacEndpoint,
    hosts: List<SavedHost>,
    statuses: Map<String, HostStatus>,
    ready: Boolean,
    storageError: String?,
    initialPairing: String?,
    onPairingRead: () -> Unit,
    onConnect: (SavedHost) -> Unit,
    onError: (String) -> Unit,
    onBack: (() -> Unit)? = null,
) {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val scope = rememberCoroutineScope()
    val palette = TetherPalette
    val listState = rememberLazyListState()
    var mode by rememberSaveable { mutableStateOf<PairMode?>(null) }
    var link by remember { mutableStateOf("") }
    var relay by remember { mutableStateOf("") }
    var hostId by remember { mutableStateOf("") }
    var code by remember { mutableStateOf("") }
    var access by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var pairing by remember { mutableStateOf(false) }
    var refreshing by remember { mutableStateOf(false) }
    var removing by remember { mutableStateOf<SavedHost?>(null) }

    LaunchedEffect(initialPairing) {
        if (initialPairing != null) {
            link = initialPairing
            mode = PairMode.Paste
            error = null
            onPairingRead()
        }
    }
    LaunchedEffect(lifecycle, endpoint, hosts.map { it.key }) {
        if (hosts.isNotEmpty()) lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                endpoint.refreshHostStatuses()
                delay(20_000L)
            }
        }
    }
    val cameraPermission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { allowed ->
        if (allowed) {
            error = null
            mode = PairMode.Scan
        } else {
            error = "相机权限未开启，可粘贴配对链接或手动输入。"
            mode = PairMode.Paste
        }
    }
    fun pair(request: () -> PairingRequest) {
        if (pairing) return
        pairing = true
        error = null
        scope.launch {
            try {
                onConnect(endpoint.pair(request()))
                link = ""
                code = ""
                access = ""
            } catch (failure: Exception) {
                if (failure is kotlinx.coroutines.CancellationException) throw failure
                error = failure.message ?: "配对失败，请重试"
            } finally {
                pairing = false
            }
        }
    }

    BackHandler(mode != null || pairing) {
        if (!pairing) {
            mode = null
            error = null
        }
    }

    if (mode == PairMode.Scan) {
        QrScanner(
            onBack = { mode = null },
            onPaste = { mode = PairMode.Paste },
            onManual = { mode = PairMode.Manual },
            onResult = { value, request ->
                link = value
                mode = PairMode.Paste
                pair { request }
            },
            onError = { detail ->
                error = detail
                mode = PairMode.Paste
            },
        )
        return
    }

    LaunchedEffect(mode, hosts.size) {
        if (mode != null) listState.scrollToItem(hosts.size + 2)
    }
    Column(Modifier.fillMaxSize().imePadding()) {
        LazyColumn(
            state = listState,
            modifier = Modifier.weight(1f).fillMaxWidth(),
            contentPadding = androidx.compose.foundation.layout.PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item {
                Row(
                    Modifier.fillMaxWidth().padding(start = 4.dp, bottom = 6.dp),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (onBack != null) {
                        IconButton(onClick = onBack, enabled = !pairing) {
                            Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "返回指挥台")
                        }
                    }
                    Icon(painterResource(R.drawable.ic_tether), null, Modifier.size(34.dp), tint = androidx.compose.ui.graphics.Color.Unspecified)
                    Column(Modifier.weight(1f)) {
                        Text("Tether", style = MaterialTheme.typography.headlineSmall)
                        Text("远程连接本机多 Agent 指挥台", style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
                    }
                    if (hosts.isNotEmpty()) {
                        IconButton(
                            enabled = !refreshing,
                            onClick = {
                                scope.launch {
                                    refreshing = true
                                    try {
                                        endpoint.refreshHostStatuses()
                                    } finally {
                                        refreshing = false
                                    }
                                }
                            },
                        ) { Icon(Icons.Default.Refresh, "刷新主机状态") }
                    }
                }
            }

            item {
                Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp), horizontalArrangement = Arrangement.SpaceBetween) {
                    Text("已配对的 Mac", style = MaterialTheme.typography.titleSmall, color = palette.textSecondary)
                    if (ready) Text("${hosts.size} 台设备", style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
                }
                if (!ready || refreshing) LinearProgressIndicator(Modifier.fillMaxWidth().padding(top = 6.dp))
                if (storageError != null) {
                    Text(storageError, Modifier.padding(top = 6.dp), color = MaterialTheme.colorScheme.error)
                } else if (ready && hosts.isEmpty()) {
                    Text("暂无已配对的 Mac", Modifier.padding(start = 4.dp, top = 6.dp), color = palette.textSecondary)
                }
            }

            items(hosts, key = { it.key }) { host ->
                val status = statuses[host.key]
                val online = status?.online == true
                val metadata = listOfNotNull(
                    host.hostInfo.transport.takeIf { it.isNotBlank() },
                    status?.rttMs?.takeIf { online }?.let { "$it ms" },
                    host.hostInfo.tetherVersion.takeIf { it.isNotBlank() }?.let { "Tether $it" },
                ).joinToString(" · ")
                TetherCard(
                    if (online) Modifier.border(1.dp, palette.accent.copy(alpha = 0.42f), MaterialTheme.shapes.large)
                    else Modifier,
                ) {
                    Row(
                        Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(9.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Box(
                            Modifier.size(38.dp).background(palette.insetBg, MaterialTheme.shapes.medium),
                            contentAlignment = Alignment.Center,
                        ) {
                            PanelGlyph(PanelIcon.Mac, if (online) palette.textPrimary else palette.textSecondary, Modifier.size(20.dp))
                        }
                        Column(Modifier.weight(1f)) {
                            Text(host.hostInfo.hostName, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            Text(
                                metadata,
                                style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                                color = palette.textSecondary,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        StatusPill(
                            when (status?.online) { true -> "在线"; false -> "离线"; null -> "未知" },
                            if (online) palette.statusOk else palette.textSecondary,
                        )
                        IconButton(
                            onClick = { removing = host },
                            modifier = Modifier.size(48.dp),
                            enabled = !pairing,
                        ) { Icon(Icons.Default.Delete, "删除 ${host.hostInfo.hostName}", tint = palette.textSecondary, modifier = Modifier.size(19.dp)) }
                    }
                    if (status?.online == true && (status.runnerIds.isNotEmpty() || (status.pendingCount ?: 0) > 0)) {
                        Spacer(Modifier.height(8.dp))
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                            verticalArrangement = Arrangement.spacedBy(5.dp),
                        ) {
                            status.runnerIds.forEach { runner -> StatusPill(runner, RunnerColor(runner)) }
                            status.pendingCount?.takeIf { it > 0 }?.let { StatusPill("$it 个待回复", palette.statusWarn) }
                        }
                    }
                    Spacer(Modifier.height(8.dp))
                    if (online) {
                        Button(
                            onClick = { onConnect(host) },
                            enabled = !pairing,
                            modifier = Modifier.fillMaxWidth(),
                            shape = MaterialTheme.shapes.medium,
                        ) { Text("连接并进入指挥台") }
                    } else {
                        OutlinedButton(
                            onClick = { onConnect(host) },
                            enabled = !pairing,
                            modifier = Modifier.fillMaxWidth(),
                            shape = MaterialTheme.shapes.medium,
                        ) { Text("连接") }
                    }
                }
            }

            item {
                TetherCard {
                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                        Box(
                            Modifier.size(36.dp).background(palette.insetBg, MaterialTheme.shapes.medium),
                            contentAlignment = Alignment.Center,
                        ) { PanelGlyph(PanelIcon.Scan, palette.accent, Modifier.size(20.dp)) }
                        Column {
                            Text("配对新的桌面端 Tether", style = MaterialTheme.typography.titleSmall)
                            Text("打开 Mac 端「设置 → 远程连接」", style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
                        }
                    }
                    Spacer(Modifier.height(8.dp))
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        OutlinedButton(
                            modifier = Modifier.weight(1f),
                            shape = MaterialTheme.shapes.medium,
                            enabled = !pairing,
                            onClick = {
                                when {
                                    !context.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY) -> {
                                        mode = PairMode.Paste
                                        error = "本机没有可用的相机，可粘贴配对链接或手动输入。"
                                    }
                                    ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED -> {
                                        mode = PairMode.Scan
                                        error = null
                                    }
                                    else -> cameraPermission.launch(Manifest.permission.CAMERA)
                                }
                            },
                        ) { Text("扫描二维码") }
                        OutlinedButton(
                            modifier = Modifier.weight(1f),
                            shape = MaterialTheme.shapes.medium,
                            border = BorderStroke(1.dp, palette.controlBorder),
                            enabled = !pairing,
                            onClick = { mode = PairMode.Manual; error = null },
                        ) { Text("输入中继地址") }
                    }
                    if (mode != PairMode.Paste) {
                        TextButton(onClick = { mode = PairMode.Paste; error = null }, enabled = !pairing) { Text("粘贴配对链接") }
                    }
                    if (mode == PairMode.Paste) {
                        OutlinedTextField(
                            value = link,
                            onValueChange = { link = it; error = null },
                            label = { Text("配对链接") },
                            placeholder = { Text("tether://pair?…") },
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
                            visualTransformation = PasswordVisualTransformation(),
                            singleLine = true,
                            enabled = !pairing,
                            modifier = Modifier.fillMaxWidth(),
                        )
                        TextButton(
                            enabled = !pairing,
                            onClick = {
                                val item = context.getSystemService(ClipboardManager::class.java)
                                    ?.primaryClip?.getItemAt(0)
                                val clipboard = (item?.text ?: item?.uri?.toString())?.toString()
                                if (clipboard.isNullOrBlank()) {
                                    error = "剪贴板中没有配对链接。"
                                } else {
                                    link = clipboard
                                    error = null
                                }
                            },
                        ) { Text("从剪贴板粘贴") }
                        Spacer(Modifier.height(6.dp))
                        Button(
                            onClick = { pair { PairingRequest.parse(link) } },
                            enabled = !pairing && link.isNotBlank(),
                            modifier = Modifier.fillMaxWidth(),
                            shape = MaterialTheme.shapes.medium,
                        ) { Text(if (pairing) "正在配对…" else "解析并配对") }
                    }
                    if (mode == PairMode.Manual) {
                        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            OutlinedTextField(relay, { relay = it; error = null }, Modifier.fillMaxWidth(), label = { Text("中继根地址") }, placeholder = { Text("wss://relay.example.com") }, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri), singleLine = true, enabled = !pairing)
                            OutlinedTextField(hostId, { hostId = it; error = null }, Modifier.fillMaxWidth(), label = { Text("主机 ID") }, singleLine = true, enabled = !pairing)
                            OutlinedTextField(code, { code = it; error = null }, Modifier.fillMaxWidth(), label = { Text("一次性配对码") }, visualTransformation = PasswordVisualTransformation(), singleLine = true, enabled = !pairing)
                            OutlinedTextField(access, { access = it; error = null }, Modifier.fillMaxWidth(), label = { Text("中继访问令牌（可选）") }, visualTransformation = PasswordVisualTransformation(), singleLine = true, enabled = !pairing)
                            Button(
                                onClick = { pair { PairingRequest.manual(relay, hostId, code, access = access.trim()) } },
                                enabled = !pairing && relay.isNotBlank() && hostId.isNotBlank() && code.isNotBlank(),
                                modifier = Modifier.fillMaxWidth(),
                                shape = MaterialTheme.shapes.medium,
                            ) { Text(if (pairing) "正在配对…" else "配对并连接") }
                        }
                    }
                    error?.let {
                        Text(
                            it,
                            Modifier.padding(top = 6.dp).semantics { liveRegion = LiveRegionMode.Polite },
                            color = MaterialTheme.colorScheme.error,
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                }
            }
        }
        if (mode == null) {
            Surface(color = palette.canvasBg) {
                Text(
                    "连接凭据由本机 Android Keystore 保护",
                    Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
                    style = MaterialTheme.typography.bodySmall,
                    color = palette.textSecondary,
                    textAlign = TextAlign.Center,
                )
            }
        }
    }

    removing?.let { host ->
        AlertDialog(
            onDismissRequest = { removing = null },
            title = { Text("删除 ${host.hostInfo.hostName}？") },
            text = { Text("本机保存的配对凭据将被移除。重新连接时需要配对。") },
            confirmButton = {
                TextButton(onClick = {
                    removing = null
                    scope.launch {
                        runCatching { endpoint.forgetHost(host.key) }.onFailure { failure ->
                            if (failure !is kotlinx.coroutines.CancellationException) onError(failure.message ?: "无法删除主机")
                        }
                    }
                }) { Text("删除", color = palette.statusErr) }
            },
            dismissButton = { TextButton(onClick = { removing = null }) { Text("取消") } },
        )
    }
}
