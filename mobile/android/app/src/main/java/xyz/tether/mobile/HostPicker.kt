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
import androidx.compose.foundation.clickable
import androidx.compose.ui.semantics.Role
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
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
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.Job
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

private enum class PairMode { Scan, Manual, Paste }

private const val PAIRING_GUIDE = "在 Mac 端打开「设置 → 插件设置 → 手机远控」\n生成一次性配对码。"
private const val KEYSTORE_NOTE = "连接凭据由本机 Android Keystore 保护"

@OptIn(ExperimentalLayoutApi::class)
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
    val windowClass = LocalWindowClass.current
    val isExpanded = windowClass == TetherWindowClass.Expanded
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

    val nearby by endpoint.nearby.collectAsStateWithLifecycle()
    var invite by remember { mutableStateOf<LanMac?>(null) }
    var verifying by remember { mutableStateOf<LanMac?>(null) }
    var sas by remember { mutableStateOf<String?>(null) }
    var verification by remember { mutableStateOf<Job?>(null) }

    LaunchedEffect(lifecycle, endpoint, mode, ready, storageError) {
        if (mode == null && ready && storageError == null) lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            try {
                endpoint.acceptInvites(context) { mac ->
                    if (pairing || invite != null || removing != null) false
                    else {
                        invite = mac
                        true
                    }
                }
            } catch (failure: Exception) {
                if (failure is CancellationException) throw failure
                onError("暂时无法接收 Mac 的局域网邀请")
            } finally {
                invite = null
            }
        }
    }

    fun verify(mac: LanMac, fromHost: Boolean) {
        if (pairing) return
        pairing = true
        verifying = mac
        invite = null
        error = null
        verification = scope.launch {
            try {
                onConnect(endpoint.pairLan(mac, fromHost) { sas = it })
            } catch (failure: Exception) {
                if (failure is CancellationException) throw failure
                onError(failure.message ?: "局域网验证失败")
            } finally {
                pairing = false
                sas = null
                verifying = null
            }
        }
    }

    invite?.let { mac ->
        AlertDialog(
            onDismissRequest = { invite = null },
            title = { Text("收到局域网验证邀请") },
            text = {
                Text("${mac.info.hostName}（${mac.address.ip}）希望连接此手机。仅在你刚刚操作的 Mac 上核对确认码。")
            },
            confirmButton = { TextButton({ verify(mac, true) }) { Text("开始验证") } },
            dismissButton = { TextButton({ invite = null }) { Text("拒绝") } },
        )
    }
    verifying?.let { mac ->
        AlertDialog(
            onDismissRequest = { verification?.cancel() },
            title = { Text("验证 ${mac.info.hostName}") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text(sas ?: "正在连接…", fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.headlineMedium)
                    Text("请核对 Mac 上的确认码。仅在两端完全一致时，在 Mac 上点同意。")
                    LinearProgressIndicator(Modifier.fillMaxWidth())
                }
            },
            confirmButton = { TextButton({ verification?.cancel() }) { Text("取消验证") } },
        )
    }

    val nearbySection: @Composable () -> Unit = {
        val available = nearby.values.filter { mac -> hosts.none { it.key == mac.info.hostId && it.lanCertFingerprint != null } }
        TetherCard {
            Text("附近的 Mac", style = MaterialTheme.typography.titleSmall, color = palette.textPrimary)
            if (available.isEmpty()) Text("在同一 Wi-Fi 下开启 Mac 的手机远控，也可以从 Mac 发起邀请。",
                style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
            for (mac in available) {
                val upgrade = hosts.any { it.key == mac.info.hostId }
                HorizontalDivider(Modifier.padding(vertical = 8.dp), color = palette.hairline)
                Text("${mac.info.hostName} · ${mac.address.ip}", color = palette.textBody)
                TextButton({ verify(mac, false) }, enabled = !pairing && ready && storageError == null) {
                    Text(if (upgrade) "发现局域网直连 · 验证后启用" else "通过局域网配对")
                }
            }
        }
    }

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

    fun startScan() {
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
    }

    fun refreshHosts() {
        if (refreshing) return
        scope.launch {
            refreshing = true
            try {
                endpoint.refreshHostStatuses()
            } finally {
                refreshing = false
            }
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
                if (failure is CancellationException) throw failure
                error = failure.message ?: "配对失败，请重试"
            } finally {
                pairing = false
            }
        }
    }

    fun pasteFromClipboard() {
        val item = context.getSystemService(ClipboardManager::class.java)
            ?.primaryClip?.getItemAt(0)
        val clipboard = (item?.text ?: item?.uri?.toString())?.toString()
        if (clipboard.isNullOrBlank()) {
            error = "剪贴板中没有配对链接。"
        } else {
            link = clipboard
            error = null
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

    val pairingCard: @Composable (PairMode?) -> Unit = { activeMode ->
        PairingCard(
            activeMode = activeMode,
            pairing = pairing,
            link = link,
            relay = relay,
            hostId = hostId,
            code = code,
            access = access,
            error = error,
            alwaysShowFooter = isExpanded,
            onSelectScan = ::startScan,
            onSelectManual = {
                mode = PairMode.Manual
                error = null
            },
            onSelectPaste = {
                mode = PairMode.Paste
                error = null
            },
            onLinkChange = { link = it; error = null },
            onRelayChange = { relay = it; error = null },
            onHostIdChange = { hostId = it; error = null },
            onCodeChange = { code = it; error = null },
            onAccessChange = { access = it; error = null },
            onPasteClipboard = ::pasteFromClipboard,
            onSubmitPaste = { pair { PairingRequest.parse(link) } },
            onSubmitManual = { pair { PairingRequest.manual(relay, hostId, code, access = access.trim()) } },
        )
    }

    if (isExpanded) {
        Column(
            Modifier.fillMaxSize().background(palette.canvasBg).imePadding(),
        ) {
            AdaptivePageContainer(maxWidth = 1240.dp) {
                Column(Modifier.fillMaxSize()) {
                    HostPickerHeader(
                        expanded = true,
                        showRefresh = hosts.isNotEmpty(),
                        refreshing = refreshing,
                        pairing = pairing,
                        onBack = onBack,
                        onRefresh = ::refreshHosts,
                        modifier = Modifier.padding(horizontal = 24.dp, vertical = 14.dp),
                    )
                    HorizontalDivider(color = palette.hairline)
                    Row(
                        Modifier.weight(1f).fillMaxWidth().padding(horizontal = 24.dp, vertical = 20.dp),
                        horizontalArrangement = Arrangement.spacedBy(24.dp),
                    ) {
                        Column(Modifier.weight(1.35f).fillMaxHeight()) {
                            PairedHostsSectionHeader(
                                count = hosts.size,
                                ready = ready,
                                refreshing = refreshing,
                                storageError = storageError,
                                modifier = Modifier.padding(bottom = 12.dp),
                            )
                            LazyColumn(
                                state = listState,
                                modifier = Modifier.weight(1f).fillMaxWidth(),
                                contentPadding = PaddingValues(bottom = 24.dp),
                                verticalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                if (ready && storageError == null && hosts.isEmpty()) {
                                    item(key = "empty") {
                                        EmptyHostsCard()
                                    }
                                }
                                items(hosts, key = { it.key }) { host ->
                                    PairedHostCard(
                                        host = host,
                                        status = statuses[host.key],
                                        pairing = pairing,
                                        onConnect = { onConnect(host) },
                                        onRemove = { removing = host },
                                    )
                                }
                            }
                        }
                        Column(
                            Modifier.weight(1f).fillMaxHeight()
                                .verticalScroll(rememberScrollState())
                                .padding(bottom = 24.dp),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Text(
                                "新增桌面端连接",
                                style = MaterialTheme.typography.titleSmall,
                                color = palette.textSecondary,
                                modifier = Modifier.padding(start = 2.dp),
                            )
                            nearbySection()
                            // 宽屏常驻右栏默认展开粘贴表单，不劫持 Back 语义。
                            pairingCard(mode ?: PairMode.Paste)
                        }
                    }
                }
            }
        }
    } else {
        val pairingItemIndex = 3 + if (ready && storageError == null && hosts.isEmpty()) 1 else hosts.size
        LaunchedEffect(mode, pairingItemIndex) {
            if (mode != null) listState.scrollToItem(pairingItemIndex)
        }
        Column(Modifier.fillMaxSize().background(palette.canvasBg).imePadding()) {
            AdaptivePageContainer(Modifier.weight(1f)) {
                LazyColumn(
                    state = listState,
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    item(key = "header") {
                        HostPickerHeader(
                            expanded = false,
                            showRefresh = hosts.isNotEmpty(),
                            refreshing = refreshing,
                            pairing = pairing,
                            onBack = onBack,
                            onRefresh = ::refreshHosts,
                            modifier = Modifier.padding(bottom = 4.dp),
                        )
                    }
                    item(key = "section") {
                        PairedHostsSectionHeader(
                            count = hosts.size,
                            ready = ready,
                            refreshing = refreshing,
                            storageError = storageError,
                        )
                    }
                    if (ready && storageError == null && hosts.isEmpty()) {
                        item(key = "empty") {
                            EmptyHostsCard()
                        }
                    }
                    items(hosts, key = { it.key }) { host ->
                        PairedHostCard(
                            host = host,
                            status = statuses[host.key],
                            pairing = pairing,
                            onConnect = { onConnect(host) },
                            onRemove = { removing = host },
                        )
                    }
                    item(key = "nearby-macs") { nearbySection() }
                    item(key = "pairing") {
                        pairingCard(mode)
                    }
                }
            }
            if (mode == null) {
                Surface(color = palette.canvasBg, tonalElevation = 0.dp) {
                    HorizontalDivider(color = palette.hairline)
                    KeystoreFooter(Modifier.padding(horizontal = 16.dp, vertical = 12.dp))
                }
            }
        }
    }

    removing?.let { host ->
        AlertDialog(
            onDismissRequest = { removing = null },
            containerColor = palette.surfaceBg,
            titleContentColor = palette.textPrimary,
            textContentColor = palette.textBody,
            title = { Text("删除 ${host.hostInfo.hostName}？") },
            text = { Text("本机保存的配对凭据及旧副本将被移除。重新连接时需要配对。") },
            confirmButton = {
                TextButton(
                    modifier = Modifier.heightIn(min = 48.dp),
                    onClick = {
                        removing = null
                        scope.launch {
                            runCatching { endpoint.forgetHost(host.key) }.onFailure { failure ->
                                if (failure !is CancellationException) onError(failure.message ?: "无法删除主机")
                            }
                        }
                    },
                ) { Text("删除", color = palette.errorText) }
            },
            dismissButton = {
                TextButton(
                    modifier = Modifier.heightIn(min = 48.dp),
                    onClick = { removing = null },
                ) { Text("取消", color = palette.textSecondary) }
            },
        )
    }
}

@Composable
private fun HostPickerHeader(
    expanded: Boolean,
    showRefresh: Boolean,
    refreshing: Boolean,
    pairing: Boolean,
    onBack: (() -> Unit)?,
    onRefresh: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val palette = TetherPalette
    Row(
        modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (onBack != null) {
            TouchIconButton(onClick = onBack, enabled = !pairing) {
                Icon(
                    Icons.AutoMirrored.Filled.ArrowBack,
                    contentDescription = "返回指挥台",
                    tint = palette.textPrimary,
                )
            }
        }
        Icon(
            painterResource(R.drawable.ic_tether),
            contentDescription = null,
            modifier = Modifier.size(if (expanded) 36.dp else 32.dp),
            tint = Color.Unspecified,
        )
        if (expanded) {
            Row(
                Modifier.weight(1f),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    "Tether · 远程多 Agent 指挥台",
                    style = MaterialTheme.typography.titleLarge,
                    color = palette.textPrimary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        } else {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(1.dp)) {
                Text("Tether", style = MaterialTheme.typography.headlineSmall, color = palette.textPrimary)
                Text(
                    "远程多 Agent 指挥台",
                    style = MaterialTheme.typography.bodySmall,
                    color = palette.textSecondary,
                )
            }
        }
        if (showRefresh) {
            TouchIconButton(onClick = onRefresh, enabled = !refreshing) {
                if (refreshing) {
                    CircularProgressIndicator(
                        Modifier.size(18.dp),
                        strokeWidth = 2.dp,
                        color = palette.accent,
                    )
                } else {
                    Icon(
                        Icons.Default.Refresh,
                        contentDescription = "刷新主机状态",
                        tint = palette.textPrimary,
                    )
                }
            }
        }
    }
}

@Composable
private fun PairedHostsSectionHeader(
    count: Int,
    ready: Boolean,
    refreshing: Boolean,
    storageError: String?,
    modifier: Modifier = Modifier,
) {
    val palette = TetherPalette
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 2.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text("已配对的 Mac", style = MaterialTheme.typography.titleSmall, color = palette.textSecondary)
            if (ready) {
                Text(
                    "$count 台设备",
                    style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                    color = palette.textMuted,
                )
            }
        }
        if (!ready || refreshing) {
            LinearProgressIndicator(
                Modifier.fillMaxWidth().height(3.dp).clip(CircleShape),
                color = palette.accent,
                trackColor = palette.insetBg,
            )
        }
        if (storageError != null) {
            Text(
                storageError,
                Modifier.fillMaxWidth()
                    .clip(MaterialTheme.shapes.medium)
                    .background(palette.errorSoft)
                    .padding(horizontal = 12.dp, vertical = 10.dp)
                    .semantics { liveRegion = LiveRegionMode.Polite },
                color = palette.errorText,
                style = MaterialTheme.typography.bodySmall,
            )
        }
    }
}

@Composable
private fun PairingGuide(title: String, icon: PanelIcon) {
    val palette = TetherPalette
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(30.dp).background(palette.accentSoft, MaterialTheme.shapes.small),
            contentAlignment = Alignment.Center) {
            PanelGlyph(icon, palette.accent, Modifier.size(18.dp))
        }
        Text(title, style = MaterialTheme.typography.titleMedium, color = palette.textPrimary)
    }
    Text(PAIRING_GUIDE, Modifier.fillMaxWidth().padding(top = 6.dp),
        style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
}

@Composable
private fun EmptyHostsCard() {
    TetherCard {
        PairingGuide("暂无已配对的 Mac", PanelIcon.Mac)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PairedHostCard(
    host: SavedHost,
    status: HostStatus?,
    pairing: Boolean,
    onConnect: () -> Unit,
    onRemove: () -> Unit,
) {
    val palette = TetherPalette
    val online = status?.online == true
    val metadata = listOfNotNull(
        status?.transport ?: host.hostInfo.transport.takeIf { it.isNotBlank() },
        status?.rttMs?.takeIf { online }?.let { if (status.transport == LAN_TRANSPORT) "局域网延迟 $it ms" else "中继延迟 $it ms" },
        host.hostInfo.tetherVersion.takeIf { it.isNotBlank() }?.let { "Tether $it" },
    ).joinToString(" · ")

    TetherCard(
        if (online) Modifier.border(1.dp, palette.accent.copy(alpha = 0.42f), MaterialTheme.shapes.large)
        else Modifier,
    ) {
        Row(
            Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            PanelGlyph(PanelIcon.Mac, if (online) palette.accent else palette.textSecondary, Modifier.size(20.dp))
            Text(
                shortHostName(host.hostInfo.hostName),
                Modifier.weight(1f),
                style = MaterialTheme.typography.titleSmall,
                color = palette.textPrimary,
            )
            StatusPill(
                when (status?.online) {
                    true -> "在线"
                    false -> "离线"
                    null -> "未知"
                },
                if (online) palette.statusOk else palette.textSecondary,
            )
            TouchIconButton(onClick = onRemove, enabled = !pairing) {
                Icon(
                    Icons.Default.Delete,
                    contentDescription = "删除 ${host.hostInfo.hostName}",
                    tint = palette.textSecondary,
                    modifier = Modifier.size(20.dp),
                )
            }
        }
        if (host.legacyCopies.isNotEmpty()) {
            Text("已加密保留 ${host.legacyCopies.size} 份旧配对凭据副本", color = palette.textSecondary)
        }
        status?.warning?.let { Text(it, color = palette.errorText) }
        if (metadata.isNotEmpty()) {
            Text(metadata, Modifier.fillMaxWidth(), style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
        }
        if (online && (status.runnerIds.isNotEmpty() || (status.pendingCount ?: 0) > 0)) {
            Spacer(Modifier.height(10.dp))
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                status.runnerIds.forEach { runner -> StatusPill(runner, RunnerColor(runner)) }
                status.pendingCount?.takeIf { it > 0 }?.let { StatusPill("$it 个待回复", palette.statusWarn) }
            }
        }
        Spacer(Modifier.height(12.dp))
        if (online) {
            Button(
                onClick = onConnect,
                enabled = !pairing,
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                shape = MaterialTheme.shapes.medium,
                colors = ButtonDefaults.buttonColors(
                    containerColor = palette.accent,
                    contentColor = palette.accentFg,
                ),
            ) {
                Text("连接并进入指挥台")
            }
        } else {
            OutlinedButton(
                onClick = onConnect,
                enabled = !pairing,
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                shape = MaterialTheme.shapes.medium,
                border = BorderStroke(1.dp, palette.controlBorder),
                colors = ButtonDefaults.outlinedButtonColors(contentColor = palette.textPrimary),
            ) {
                Text("连接")
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PairingCard(
    activeMode: PairMode?,
    pairing: Boolean,
    link: String,
    relay: String,
    hostId: String,
    code: String,
    access: String,
    error: String?,
    alwaysShowFooter: Boolean,
    onSelectScan: () -> Unit,
    onSelectManual: () -> Unit,
    onSelectPaste: () -> Unit,
    onLinkChange: (String) -> Unit,
    onRelayChange: (String) -> Unit,
    onHostIdChange: (String) -> Unit,
    onCodeChange: (String) -> Unit,
    onAccessChange: (String) -> Unit,
    onPasteClipboard: () -> Unit,
    onSubmitPaste: () -> Unit,
    onSubmitManual: () -> Unit,
) {
    val palette = TetherPalette
    val fieldColors = OutlinedTextFieldDefaults.colors(
        focusedBorderColor = palette.accent,
        unfocusedBorderColor = palette.controlBorder,
        focusedLabelColor = palette.accent,
        unfocusedLabelColor = palette.textSecondary,
        focusedTextColor = palette.textPrimary,
        unfocusedTextColor = palette.textPrimary,
        cursorColor = palette.accent,
        focusedPlaceholderColor = palette.textMuted,
        unfocusedPlaceholderColor = palette.textMuted,
    )

    TetherCard {
        PairingGuide("配对新的桌面端 Tether", PanelIcon.Scan)
        Spacer(Modifier.height(10.dp))
        PairModeButton(
            modifier = Modifier.fillMaxWidth(),
            label = "扫描二维码",
            selected = activeMode == PairMode.Scan,
            enabled = !pairing,
            onClick = onSelectScan,
            icon = { tint -> PanelGlyph(PanelIcon.Scan, tint, Modifier.size(18.dp)) },
        )
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            PairModeButton(
                modifier = Modifier.weight(1f),
                label = "粘贴配对链接",
                selected = activeMode == PairMode.Paste,
                enabled = !pairing,
                onClick = onSelectPaste,
                icon = { tint -> PanelGlyph(PanelIcon.Link, tint, Modifier.size(16.dp)) },
            )
            PairModeButton(
                modifier = Modifier.weight(1f),
                label = "输入中继地址",
                selected = activeMode == PairMode.Manual,
                enabled = !pairing,
                onClick = onSelectManual,
                icon = { tint -> PluginIcon("globe", tint, Modifier.size(16.dp)) },
            )
        }

        if (activeMode == PairMode.Paste) {
            Spacer(Modifier.height(14.dp))
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = link,
                    onValueChange = onLinkChange,
                    label = { Text("配对链接") },
                    placeholder = { Text("tether://pair?…") },
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
                    visualTransformation = PasswordVisualTransformation(),
                    singleLine = true,
                    enabled = !pairing,
                    colors = fieldColors,
                    modifier = Modifier.fillMaxWidth(),
                )
                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        "内容已隐去显示",
                        style = MaterialTheme.typography.labelSmall,
                        color = palette.textMuted,
                    )
                    TextButton(
                        enabled = !pairing,
                        onClick = onPasteClipboard,
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) {
                        PluginIcon("copy", palette.accent, Modifier.size(16.dp))
                        Text("从剪贴板粘贴", Modifier.padding(start = 6.dp), color = palette.accent)
                    }
                }
                Button(
                    onClick = onSubmitPaste,
                    enabled = !pairing && link.isNotBlank(),
                    modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                    shape = MaterialTheme.shapes.medium,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = palette.accent,
                        contentColor = palette.accentFg,
                    ),
                ) {
                    Text(if (pairing) "正在配对…" else "解析并配对")
                }
            }
        }

        if (activeMode == PairMode.Manual) {
            Spacer(Modifier.height(14.dp))
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedTextField(
                    value = relay,
                    onValueChange = onRelayChange,
                    modifier = Modifier.fillMaxWidth(),
                    label = { Text("中继根地址") },
                    placeholder = { Text("wss://relay.example.com") },
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
                    singleLine = true,
                    enabled = !pairing,
                    colors = fieldColors,
                )
                OutlinedTextField(
                    value = hostId,
                    onValueChange = onHostIdChange,
                    modifier = Modifier.fillMaxWidth(),
                    label = { Text("主机 ID") },
                    singleLine = true,
                    enabled = !pairing,
                    colors = fieldColors,
                )
                OutlinedTextField(
                    value = code,
                    onValueChange = onCodeChange,
                    modifier = Modifier.fillMaxWidth(),
                    label = { Text("一次性配对码") },
                    visualTransformation = PasswordVisualTransformation(),
                    singleLine = true,
                    enabled = !pairing,
                    colors = fieldColors,
                )
                OutlinedTextField(
                    value = access,
                    onValueChange = onAccessChange,
                    modifier = Modifier.fillMaxWidth(),
                    label = { Text("中继访问令牌（可选）") },
                    visualTransformation = PasswordVisualTransformation(),
                    singleLine = true,
                    enabled = !pairing,
                    colors = fieldColors,
                )
                Button(
                    onClick = onSubmitManual,
                    enabled = !pairing && relay.isNotBlank() && hostId.isNotBlank() && code.isNotBlank(),
                    modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                    shape = MaterialTheme.shapes.medium,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = palette.accent,
                        contentColor = palette.accentFg,
                    ),
                ) {
                    Text(if (pairing) "正在配对…" else "配对并连接")
                }
            }
        }

        error?.let { detail ->
            Spacer(Modifier.height(12.dp))
            Row(
                Modifier.fillMaxWidth()
                    .clip(MaterialTheme.shapes.medium)
                    .background(palette.errorSoft)
                    .padding(horizontal = 12.dp, vertical = 10.dp)
                    .semantics { liveRegion = LiveRegionMode.Polite },
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                PluginIcon("circle-alert", palette.errorText, Modifier.size(16.dp))
                Text(
                    detail,
                    color = palette.errorText,
                    style = MaterialTheme.typography.bodySmall,
                )
            }
        }

        if (alwaysShowFooter) {
            Spacer(Modifier.height(16.dp))
            HorizontalDivider(color = palette.hairline)
            KeystoreFooter(Modifier.padding(top = 12.dp))
        }
    }
}

@Composable
private fun PairModeButton(
    modifier: Modifier,
    label: String,
    selected: Boolean,
    enabled: Boolean,
    onClick: () -> Unit,
    icon: @Composable (Color) -> Unit,
) {
    val palette = TetherPalette
    val contentColor = when {
        !enabled -> palette.textMuted
        selected -> palette.accent
        else -> palette.textPrimary
    }
    val shape = MaterialTheme.shapes.medium
    Row(
        modifier.clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(vertical = 3.dp)
            .background(if (selected) palette.accentSoft else palette.surfaceBg, shape)
            .border(1.dp, if (selected && enabled) palette.accent else palette.controlBorder, shape)
            .heightIn(min = 42.dp).padding(horizontal = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        icon(contentColor)
        Text(label, style = MaterialTheme.typography.labelLarge, color = contentColor)
    }
}

@Composable
private fun KeystoreFooter(modifier: Modifier = Modifier) {
    val palette = TetherPalette
    Row(
        modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        PluginIcon("lock-keyhole", palette.textSecondary, Modifier.size(14.dp))
        Text(
            KEYSTORE_NOTE,
            style = MaterialTheme.typography.bodySmall,
            color = palette.textSecondary,
            textAlign = TextAlign.Center,
        )
    }
}
