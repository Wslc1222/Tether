package xyz.tether.mobile

import android.content.ClipData
import android.content.ClipboardManager
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Menu
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.InputChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.Dp
import kotlin.math.roundToInt
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

internal const val PHOTO_LIMIT = 5

@Composable
fun SessionDetail(
    sessionId: String,
    endpoint: SessionEndpoint,
    pluginActions: @Composable () -> Unit = {},
    pluginFooter: @Composable () -> Unit = {},
    onMenu: () -> Unit,
    onNewSession: () -> Unit,
    onDeleted: () -> Unit,
    onOpenSession: (String) -> Unit,
    onRetry: (() -> Unit)?,
    onError: (String) -> Unit,
) {
    val connection by endpoint.state.collectAsState()
    val hostKey = connection.hostKey
    val state = connection.sessionState
    val session = state.sessions[sessionId]
    val runner = state.runners.firstOrNull { it.id == session?.runnerId }
    val running = session?.status == SessionStatus.Running
    val connected = connection.phase == ConnectionPhase.CONNECTED
    val canEdit = connected && session != null && (!running || runner?.supportsSteer == true)
    val palette = LocalTetherPalette.current
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val listState = rememberLazyListState()
    var menuOpen by remember { mutableStateOf(false) }
    var confirmingDeletion by remember { mutableStateOf(false) }
    var acting by remember(sessionId) { mutableStateOf(false) }
    var stopping by remember(sessionId) { mutableStateOf(false) }
    var loadingTimeline by remember(sessionId, state.snapshotGeneration) { mutableStateOf(false) }
    var timelineError by remember(sessionId, state.snapshotGeneration) { mutableStateOf<String?>(null) }
    var draft by rememberSaveable(sessionId) { mutableStateOf("") }
    var attachments by remember(sessionId) { mutableStateOf(emptyList<Uri>()) }
    val uploaded = remember(sessionId) { mutableStateMapOf<Uri, ImageAttachment>() }
    val picker = rememberLauncherForActivityResult(
        ActivityResultContracts.PickMultipleVisualMedia(PHOTO_LIMIT),
    ) { uris -> attachments = (attachments + uris).distinct().take(PHOTO_LIMIT) }

    fun act(action: suspend () -> Unit) {
        if (acting) return
        acting = true
        scope.launch {
            try {
                remoteAction(onError, action)
            } finally {
                acting = false
            }
        }
    }

    fun stop() {
        if (stopping) return
        stopping = true
        val hostKey = connection.hostKey
        scope.launch {
            try {
                remoteAction(onError) { endpoint.cancelSession(sessionId, expectedHostKey = hostKey) }
            } finally {
                stopping = false
            }
        }
    }

    suspend fun loadTimeline(older: Boolean) {
        if (loadingTimeline) return
        loadingTimeline = true
        timelineError = null
        val hostKey = connection.hostKey
        try {
            remoteAction({ timelineError = it }) {
                if (older) endpoint.loadOlderTimeline(sessionId, expectedHostKey = hostKey)
                else endpoint.openTimeline(sessionId, expectedHostKey = hostKey)
                if (!older) listState.scrollToItem(0)
            }
        } finally {
            loadingTimeline = false
        }
    }

    LaunchedEffect(sessionId, connected, state.snapshotGeneration) {
        if (connected && state.needsTimeline(sessionId)) loadTimeline(older = false)
    }
    DisposableEffect(sessionId, hostKey, endpoint) {
        onDispose { endpoint.closeTimeline(sessionId, hostKey) }
    }

    Column(Modifier.fillMaxSize().imePadding()) {
        val usage = state.usages[sessionId] ?: session?.usage
        val contextUsage = usage?.context
        val workspace = state.workspaces.firstOrNull { it.id == session?.workspaceId }
        val model = usage?.model ?: session?.model
        val usageText = contextUsage?.let {
            listOfNotNull(compactTokens(it.usedTokens), it.windowTokens?.let(::compactTokens)).joinToString("/")
        }
        val runnerText = session?.let { listOfNotNull(runner?.displayName ?: it.runnerId, model).joinToString(" ") }
        ConversationHeader(
            title = session?.title?.ifBlank { "未命名会话" } ?: "会话",
            subtitle = listOfNotNull(workspace?.name, runnerText, usageText).joinToString(" · "),
            onMenu = onMenu,
            pendingCount = (state.pendingSessionIds - sessionId).size,
            usage = usage,
        ) {
            pluginActions()
            IconButton(onClick = onNewSession, enabled = connected, modifier = Modifier.size(40.dp)) {
                Box(
                    Modifier.size(36.dp).clip(RoundedCornerShape(11.dp)).background(palette.insetBg),
                    contentAlignment = Alignment.Center,
                ) { Icon(Icons.Filled.Add, "新建会话", Modifier.size(20.dp)) }
            }
            Box {
                IconButton(onClick = { menuOpen = true }, modifier = Modifier.size(40.dp)) {
                    Icon(Icons.Filled.MoreVert, contentDescription = "更多", modifier = Modifier.rotate(90f))
                }
                DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                    DropdownMenuItem(
                        text = { Text("复制会话 ID") },
                        onClick = {
                            menuOpen = false
                            context.getSystemService(ClipboardManager::class.java)
                                .setPrimaryClip(ClipData.newPlainText("Tether 会话 ID", sessionId))
                        },
                    )
                    DropdownMenuItem(
                        text = { Text("停止") },
                        enabled = connected && running && !stopping,
                        onClick = { menuOpen = false; stop() },
                    )
                    DropdownMenuItem(
                        text = { Text("删除会话", color = if (connected && !acting) palette.statusErr else palette.textSecondary) },
                        enabled = connected && session != null && !acting,
                        onClick = { menuOpen = false; confirmingDeletion = true },
                    )
                }
            }
        }
        val approval = state.approvals[sessionId]
        val question = state.questions[sessionId]
        val keyboardVisible = WindowInsets.ime.getBottom(LocalDensity.current) > 0
        if (!keyboardVisible || (approval == null && question == null)) OtherPendingBanner(state, sessionId, onOpenSession)
        ConnectionBanner(connection, onRetry)

        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
            val controlMaxHeight = controlViewportHeight(maxHeight)
            Column(Modifier.fillMaxSize()) {
                SessionTimeline(
                    window = state.timeline?.takeIf { it.sessionId == sessionId },
                    listState = listState,
                    runnerId = session?.runnerId.orEmpty(),
                    runnerName = runner?.displayName ?: session?.runnerId.orEmpty(),
                    running = running,
                    loading = loadingTimeline,
                    connected = connected,
                    error = timelineError,
                    onOlder = { scope.launch { loadTimeline(older = true) } },
                    onLatest = { scope.launch { loadTimeline(older = false) } },
                    modifier = Modifier.weight(1f),
                )
                if (approval != null || question != null) {
                    Column(
                        Modifier.fillMaxWidth().heightIn(max = controlMaxHeight)
                            .verticalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = if (keyboardVisible) 3.dp else 8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        approval?.let { item ->
                            ApprovalCard(item, connected && !acting) { optionId ->
                                val hostKey = connection.hostKey
                                act { endpoint.respondApproval(sessionId, item.approvalId, optionId, expectedHostKey = hostKey) }
                            }
                        }
                        question?.let { item ->
                            QuestionCard(item, connected && !acting) { answers ->
                                val hostKey = connection.hostKey
                                act { endpoint.answerQuestion(sessionId, item.questionId, answers, expectedHostKey = hostKey) }
                            }
                        }
                    }
                }
            }
        }
        pluginFooter()
        ConversationComposer(
            draft = draft,
            onDraft = { draft = it },
            placeholder = when {
                !connected -> "主机连接已断开"
                running && !canEdit -> "执行器暂不支持运行中插话"
                running -> "运行中可随时插话…"
                else -> "输入指令…"
            },
            enabled = canEdit && !acting,
            sending = acting,
            attachments = attachments,
            onRemove = { uri -> attachments = attachments - uri; uploaded.remove(uri) },
            onAttach = if (runner?.supportsImages == true) {
                { picker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) }
            } else null,
            onStop = if (running) ::stop else null,
            stopEnabled = connected && !stopping,
            onSend = if (!running || runner?.supportsSteer == true) {
                {
                    val prompt = draft.trim()
                    val images = attachments
                    act {
                        val remoteImages = images.map { uri ->
                            uploaded[uri] ?: endpoint.uploadImage(uri, expectedHostKey = hostKey)
                                .also { uploaded[uri] = it }
                        }
                        if (running) endpoint.submitFollowUp(sessionId, prompt, remoteImages, expectedHostKey = hostKey)
                        else endpoint.sendPrompt(sessionId, prompt, remoteImages, expectedHostKey = hostKey)
                        draft = ""
                        attachments = emptyList()
                        uploaded.clear()
                    }
                }
            } else null,
        )
    }

    if (confirmingDeletion) {
        AlertDialog(
            onDismissRequest = { confirmingDeletion = false },
            title = { Text("删除会话？") },
            text = { Text("此会话及其 Tether 记录将从 Mac 移除。") },
            confirmButton = {
                TextButton(
                    enabled = connected && !acting,
                    onClick = {
                        confirmingDeletion = false
                        val hostKey = connection.hostKey
                        act {
                            endpoint.deleteSession(sessionId, expectedHostKey = hostKey)
                            onDeleted()
                        }
                    },
                ) { Text("删除", color = palette.statusErr) }
            },
            dismissButton = { TextButton(onClick = { confirmingDeletion = false }) { Text("取消") } },
        )
    }
}

internal fun controlViewportHeight(available: Dp): Dp = minOf(available, maxOf(80.dp, available * 0.58f))

private fun compactTokens(amount: Long): String = when {
    amount < 1_000 -> amount.toString()
    amount < 1_000_000 -> "${(amount / 1000.0).roundToInt()}K"
    else -> "%.1fM".format(amount / 1_000_000.0)
}

@Composable
internal fun ConversationHeader(
    title: String,
    onMenu: () -> Unit,
    pendingCount: Int,
    subtitle: String = "",
    usage: SessionUsage? = null,
    actions: @Composable () -> Unit = {},
) {
    val palette = TetherPalette
    var showingUsage by remember { mutableStateOf(false) }
    val context = usage?.context
    val window = context?.windowTokens?.takeIf { it > 0 }
    val tokens = usage?.lastTurn ?: usage?.sessionTotal
    val input = tokens?.inputTokens?.takeIf { it > 0 }
    val cached = tokens?.cachedInputTokens
    val canShowUsage = context != null || tokens != null
    Column(Modifier.fillMaxWidth().background(palette.railBg)) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 54.dp).padding(end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = onMenu) {
                BadgedBox(badge = {
                    if (pendingCount > 0) Badge(containerColor = palette.statusWarn, contentColor = palette.pendingBadgeForeground) {
                        Text(if (pendingCount > 99) "99+" else pendingCount.toString())
                    }
                }) {
                    Icon(Icons.Filled.Menu, "工作区抽屉", Modifier.size(22.dp), palette.textPrimary)
                }
            }
            Box(Modifier.weight(1f)) {
                Column(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp))
                        .clickable(enabled = canShowUsage, role = Role.Button, onClickLabel = "查看上下文和缓存用量") {
                            showingUsage = true
                        }.padding(vertical = 6.dp),
                ) {
                    Text(title, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (subtitle.isNotBlank()) {
                        Text(subtitle, style = MaterialTheme.typography.labelSmall, color = palette.textSecondary,
                            maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
                DropdownMenu(showingUsage, { showingUsage = false }) {
                    Column(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(5.dp)) {
                        Text("上下文用量", style = MaterialTheme.typography.titleSmall)
                        if (context != null) {
                            val capacity = window?.let { " / " + "%,d".format(it) }.orEmpty()
                            Text("%,d".format(context.usedTokens) + capacity + " tokens", style = MaterialTheme.typography.bodySmall)
                        }
                        tokens?.inputTokens?.let { Text("输入 ${"%,d".format(it)}", style = MaterialTheme.typography.bodySmall) }
                        tokens?.outputTokens?.let { Text("输出 ${"%,d".format(it)}", style = MaterialTheme.typography.bodySmall) }
                        if (cached != null) {
                            val hit = input?.let { " · ${(100.0 * cached / it).coerceIn(0.0, 100.0).roundToInt()}%" }.orEmpty()
                            Text("缓存命中 ${"%,d".format(cached)}$hit", style = MaterialTheme.typography.bodySmall)
                        }
                        tokens?.cacheWriteTokens?.let { Text("缓存写入 ${"%,d".format(it)}", style = MaterialTheme.typography.bodySmall) }
                    }
                }
            }
            actions()
        }
        if (context != null && window != null) {
            val fraction = (context.usedTokens.toDouble() / window).coerceIn(0.0, 1.0).toFloat()
            Box(Modifier.fillMaxWidth().height(2.dp).background(palette.hairline)) {
                Box(Modifier.fillMaxWidth(fraction).height(2.dp).background(palette.accent))
            }
        } else HorizontalDivider(color = palette.hairline)
    }
}

@Composable
internal fun OtherPendingBanner(state: SessionState, currentId: String?, onOpen: (String) -> Unit) {
    val otherIds = state.pendingSessionIds - currentId
    val targetId = otherIds.maxByOrNull { state.sessions[it]?.displayTimestamp ?: 0L } ?: return
    val palette = TetherPalette
    val workspace = state.workspaces.firstOrNull { it.id == state.sessions[targetId]?.workspaceId }
    val label = workspace?.name ?: state.sessions[targetId]?.title?.takeIf(String::isNotBlank) ?: "其他会话"
    val prompt = when {
        targetId in state.approvals && targetId in state.questions -> "有审批和问题待处理"
        targetId in state.approvals -> "有 1 项命令待确认"
        else -> "有 1 项问题待回答"
    }
    val shape = RoundedCornerShape(10.dp)
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 6.dp).clip(shape)
            .background(palette.statusWarn.copy(alpha = 0.08f)).border(1.dp, palette.statusWarn.copy(alpha = 0.31f), shape)
            .clickable(role = Role.Button) { onOpen(targetId) }.heightIn(min = 32.dp).padding(horizontal = 9.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        StatusDot(palette.statusWarn)
        Text("$label · $prompt", Modifier.weight(1f), style = MaterialTheme.typography.labelSmall, maxLines = 1,
            overflow = TextOverflow.Ellipsis)
        Text("切换处理", style = MaterialTheme.typography.labelSmall,
            color = if (palette.dark) palette.statusWarn else palette.textPrimary)
        Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, Modifier.size(13.dp), palette.textSecondary)
    }
}

@Composable
internal fun ConnectionBanner(connection: EndpointState, onRetry: (() -> Unit)?) {
    if (connection.phase == ConnectionPhase.CONNECTED) return
    val palette = TetherPalette
    val label = when (connection.phase) {
        ConnectionPhase.CONNECTING, ConnectionPhase.AUTHENTICATING -> "正在连接主机…"
        ConnectionPhase.RECONNECTING -> "正在重新连接主机…"
        ConnectionPhase.HOST_OFFLINE -> "Mac 当前离线"
        ConnectionPhase.ERROR -> connection.error ?: "主机连接失败"
        else -> "主机未连接"
    }
    Row(
        Modifier.fillMaxWidth().background(palette.railBg).heightIn(min = 34.dp).padding(horizontal = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
        if (connection.phase == ConnectionPhase.ERROR && onRetry != null) TextButton(onClick = onRetry) { Text("重试") }
    }
}

@Composable
internal fun ConversationComposer(
    draft: String,
    onDraft: (String) -> Unit,
    placeholder: String,
    enabled: Boolean,
    sending: Boolean,
    attachments: List<Uri>,
    onRemove: (Uri) -> Unit,
    onAttach: (() -> Unit)?,
    onSend: (() -> Unit)?,
    onStop: (() -> Unit)? = null,
    stopEnabled: Boolean = false,
) {
    val palette = TetherPalette
    val shape = RoundedCornerShape(12.dp)
    HorizontalDivider(color = palette.hairline)
    Column(Modifier.fillMaxWidth().background(palette.railBg).padding(horizontal = 12.dp, vertical = 6.dp)) {
        AttachmentChips(attachments, onRemove.takeUnless { sending })
        Row(verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            if (onAttach != null) {
                FilledIconButton(
                    enabled = enabled && !sending && attachments.size < PHOTO_LIMIT,
                    onClick = onAttach, shape = shape,
                    colors = androidx.compose.material3.IconButtonDefaults.filledIconButtonColors(
                        containerColor = palette.insetBg, contentColor = palette.textSecondary,
                    ),
                ) { ScreenshotIcon("添加截图") }
            }
            BasicTextField(
                value = draft,
                onValueChange = onDraft,
                enabled = enabled && !sending,
                textStyle = MaterialTheme.typography.bodyMedium.copy(color = palette.textPrimary),
                minLines = 1,
                maxLines = 4,
                cursorBrush = SolidColor(palette.accent),
                modifier = Modifier.weight(1f),
                decorationBox = { inputField ->
                    Box(
                        Modifier.fillMaxWidth().heightIn(min = 44.dp).clip(shape).background(palette.surfaceBg)
                            .border(1.dp, palette.controlBorder, shape).padding(horizontal = 10.dp, vertical = 9.dp),
                        contentAlignment = Alignment.CenterStart,
                    ) {
                        if (draft.isEmpty()) Text(placeholder, style = MaterialTheme.typography.bodyMedium, color = palette.textSecondary,
                            maxLines = 1, overflow = TextOverflow.Ellipsis)
                        inputField()
                    }
                },
            )
            if (onStop != null) {
                IconButton(onClick = onStop, enabled = stopEnabled, modifier = Modifier.border(1.dp, palette.statusErr, shape)) {
                    Canvas(Modifier.size(14.dp).semantics { contentDescription = "停止会话" }) {
                        val radius = 3.dp.toPx()
                        drawRoundRect(palette.statusErr, cornerRadius = CornerRadius(radius))
                    }
                }
            }
            if (onSend != null) {
                FilledIconButton(
                    enabled = enabled && !sending && (draft.isNotBlank() || attachments.isNotEmpty()),
                    onClick = onSend, shape = shape,
                ) {
                    if (sending) androidx.compose.material3.CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                    else Canvas(Modifier.size(19.dp).semantics { contentDescription = if (onStop == null) "发送" else "发送插话" }) {
                        val center = size.width / 2
                        val top = size.height * 0.2f
                        val end = size.height * 0.82f
                        val width = 2.dp.toPx()
                        val color = palette.accentFg
                        drawLine(color, Offset(center, top), Offset(center, end), strokeWidth = width)
                        drawLine(color, Offset(center, top), Offset(size.width * 0.18f, size.height / 2), strokeWidth = width)
                        drawLine(color, Offset(center, top), Offset(size.width * 0.82f, size.height / 2), strokeWidth = width)
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ApprovalCard(
    approval: PendingApproval,
    enabled: Boolean,
    onDecision: (String?) -> Unit,
) {
    val palette = LocalTetherPalette.current
    var expanded by rememberSaveable(approval.approvalId) { mutableStateOf(true) }
    PendingControlCard {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(Icons.Filled.Lock, contentDescription = null, tint = palette.statusWarn, modifier = Modifier.size(19.dp))
            Text(approval.title, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
            StatusPill("待确认", palette.statusWarn)
            TextButton(onClick = { expanded = !expanded }) { Text(if (expanded) "收起" else "展开") }
        }
        if (!expanded) return@PendingControlCard
        approval.detail?.takeIf { it.isNotBlank() }?.let {
            CodeBlock(it, modifier = Modifier.padding(top = 9.dp))
        }
        fun rank(option: ApprovalOption): Int = when {
            !option.allow -> 0
            option.id in listOf("acceptForSession", "session", "allow_session") || option.label.contains("本会话") -> 1
            option.id in listOf("accept", "allow_once", "turn") || option.label.contains("一次") -> 3
            else -> 2
        }
        FlowRow(
            Modifier.fillMaxWidth().padding(top = 4.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End),
        ) {
            if (approval.options.none { !it.allow && it.label.startsWith("拒绝") }) {
                TextButton(onClick = { onDecision(null) }, enabled = enabled) { Text("拒绝") }
            }
            approval.options.sortedBy(::rank).forEach { option ->
                val label = when (rank(option)) {
                    1 -> "本会话允许"
                    3 -> if (option.id == "turn") option.label else "本次允许"
                    else -> option.label
                }
                when (rank(option)) {
                    3 -> Button(onClick = { onDecision(option.id) }, enabled = enabled) { Text(label) }
                    0 -> TextButton(onClick = { onDecision(option.id) }, enabled = enabled) { Text(label) }
                    else -> OutlinedButton(onClick = { onDecision(option.id) }, enabled = enabled) { Text(label) }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun QuestionCard(
    request: PendingUserQuestion,
    enabled: Boolean,
    onAnswer: (List<UserQuestionAnswer>?) -> Unit,
) {
    val palette = LocalTetherPalette.current
    var page by remember(request.questionId) { mutableStateOf(0) }
    val selections = remember(request.questionId) { mutableStateMapOf<String, List<String>>() }
    val custom = remember(request.questionId) { mutableStateMapOf<String, String>() }
    val question = request.questions.getOrNull(page)
    val selected = question?.let { selections[it.id] }.orEmpty()
    val customText = question?.let { custom[it.id] }.orEmpty()
    val firstPage = page == 0
    val lastPage = page >= request.questions.lastIndex
    var expanded by rememberSaveable(request.questionId) { mutableStateOf(true) }
    PendingControlCard {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                "待回答",
                style = MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.weight(1f),
            )
            if (request.questions.size > 1) {
                Text("${page + 1} / ${request.questions.size}", style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
            }
            TextButton(onClick = { expanded = !expanded }) { Text(if (expanded) "收起" else "展开") }
        }
        if (!expanded) return@PendingControlCard
        if (firstPage) {
            request.message?.takeIf { it.isNotBlank() && it != question?.prompt }?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, color = palette.textSecondary, modifier = Modifier.padding(top = 6.dp))
            }
        }
        if (question != null) {
            question.header?.takeIf { it.isNotBlank() && it != question.prompt }?.let {
                Text(it, style = MaterialTheme.typography.labelMedium, color = palette.textSecondary, modifier = Modifier.padding(top = 8.dp))
            }
            Text(question.prompt, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(top = 4.dp, bottom = 2.dp))
            Column(if (question.multiSelect) Modifier else Modifier.selectableGroup()) {
                question.options.forEach { option ->
                    val checked = option.value in selected
                    val click = {
                        selections[question.id] = when {
                            !question.multiSelect -> listOf(option.value)
                            checked -> selected - option.value
                            else -> selected + option.value
                        }
                        if (!question.multiSelect) custom.remove(question.id)
                        Unit
                    }
                    val selection = if (question.multiSelect) {
                        Modifier.toggleable(checked, enabled = enabled, role = Role.Checkbox, onValueChange = { click() })
                    } else {
                        Modifier.selectable(checked, enabled = enabled, role = Role.RadioButton, onClick = click)
                    }
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 48.dp).then(selection).padding(end = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        if (question.multiSelect) Checkbox(checked, onCheckedChange = null, enabled = enabled)
                        else RadioButton(checked, onClick = null, enabled = enabled)
                        Column(Modifier.padding(vertical = 6.dp)) {
                            Text(option.label, style = MaterialTheme.typography.bodyMedium)
                            option.description?.takeIf { it.isNotBlank() }?.let {
                                Text(it, style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
                            }
                        }
                    }
                }
            }
            if (question.allowCustom || question.options.isEmpty()) {
                OutlinedTextField(
                    value = customText,
                    onValueChange = {
                        custom[question.id] = it
                        if (!question.multiSelect && it.isNotBlank()) selections.remove(question.id)
                    },
                    label = { Text(if (question.options.isEmpty()) "输入回答" else "自行补充") },
                    modifier = Modifier.fillMaxWidth().padding(top = 2.dp),
                    enabled = enabled,
                    maxLines = if (question.secret) 1 else 3,
                    visualTransformation = if (question.secret) PasswordVisualTransformation() else VisualTransformation.None,
                    keyboardOptions = KeyboardOptions(
                        keyboardType = if (question.secret) KeyboardType.Password else KeyboardType.Text,
                    ),
                )
            }
        }
        FlowRow(
            Modifier.fillMaxWidth().padding(top = 5.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End),
        ) {
            TextButton(onClick = { onAnswer(null) }, enabled = enabled) { Text("跳过") }
            if (!firstPage) TextButton(onClick = { page-- }, enabled = enabled) { Text("上一题") }
            if (question != null) {
                Button(
                    onClick = {
                        if (lastPage) {
                            onAnswer(request.questions.map {
                                UserQuestionAnswer(it.id, selections[it.id].orEmpty(), custom[it.id]?.takeIf(String::isNotBlank))
                            })
                        } else {
                            page++
                        }
                    },
                    enabled = enabled && (selected.isNotEmpty() || customText.isNotBlank()),
                ) { Text(if (lastPage) "提交回答" else "下一题") }
            }
        }
    }
}

@Composable
private fun PendingControlCard(content: @Composable () -> Unit) {
    val palette = TetherPalette
    val shape = RoundedCornerShape(14.dp)
    Column(
        Modifier.fillMaxWidth().clip(shape).background(palette.statusWarn.copy(alpha = 0.06f))
            .border(1.dp, palette.statusWarn.copy(alpha = 0.34f), shape).padding(horizontal = 10.dp, vertical = 2.dp),
    ) { content() }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun AttachmentChips(attachments: List<Uri>, onRemove: ((Uri) -> Unit)?) {
    if (attachments.isEmpty()) return
    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        attachments.forEachIndexed { index, uri ->
            InputChip(
                selected = false,
                enabled = onRemove != null,
                onClick = { onRemove?.invoke(uri) },
                label = { Text("截图 ${index + 1}") },
                trailingIcon = { Icon(Icons.Filled.Close, contentDescription = "移除截图 ${index + 1}", modifier = Modifier.size(16.dp)) },
            )
        }
    }
}

@Composable
internal fun ScreenshotIcon(description: String) {
    val color = androidx.compose.material3.LocalContentColor.current
    Canvas(Modifier.size(23.dp).semantics { contentDescription = description }) {
        val unit = size.width / 24
        val stroke = 1.65f * unit
        drawRoundRect(
            color,
            topLeft = Offset(3 * unit, 4 * unit),
            size = Size(18 * unit, 16 * unit),
            cornerRadius = CornerRadius(2 * unit),
            style = Stroke(stroke),
        )
        drawCircle(color, radius = 1.6f * unit, center = Offset(8 * unit, 9 * unit))
        val ridge = Path().apply {
            moveTo(5 * unit, 17 * unit)
            lineTo(10 * unit, 13 * unit)
            lineTo(12.5f * unit, 15 * unit)
            lineTo(16 * unit, 11 * unit)
            lineTo(20 * unit, 15 * unit)
        }
        drawPath(ridge, color, style = Stroke(stroke))
    }
}

internal suspend fun remoteAction(onError: (String) -> Unit, action: suspend () -> Unit) {
    try {
        action()
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Exception) {
        onError(error.message ?: "操作失败，请重试")
    }
}

internal fun thinkingLabel(level: String): String = when (level) {
    "minimal" -> "极低"
    "low" -> "低"
    "medium" -> "中"
    "high" -> "高"
    "xhigh" -> "极高"
    "max" -> "最高"
    else -> level
}
