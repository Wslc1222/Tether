@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
package xyz.tether.mobile

import android.content.ClipData
import android.content.ClipboardManager
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.LocalSaveableStateRegistry
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

internal const val PHOTO_LIMIT = 5

// 执行器可以在不同轮次复用局部 ID，提交和编辑进度必须跟随完整请求。
internal data class ControlKey(val requestId: String, val localId: String)

internal val PendingApproval.controlKey get() = ControlKey(requestId, approvalId)
internal val PendingUserQuestion.controlKey get() = ControlKey(requestId, questionId)

internal class QuestionProgress(val key: ControlKey) {
    var page by mutableStateOf(0)
    val selections = mutableStateMapOf<String, List<String>>()
    val custom = mutableStateMapOf<String, String>()
}

internal data class ApprovalChoice(val optionId: String?, val label: String, val allow: Boolean)

internal fun approvalChoices(approval: PendingApproval): List<ApprovalChoice> = buildList {
    // null 是协议的显式拒绝。即使执行器同时返回 decline/cancel，也不能相互替换。
    add(ApprovalChoice(null, "拒绝请求", false))
    approval.options.forEach { option ->
        add(ApprovalChoice(option.id, option.label.ifBlank { option.id }, option.allow))
    }
}

internal class ConversationState(val hostKey: String, private val scope: CoroutineScope) {
    val pane = SupportingPaneState()
    var draft by mutableStateOf("")
    var attachments by mutableStateOf(emptyList<Uri>())
    val uploaded = mutableMapOf<Uri, ImageAttachment>()
    var preparedSessionId by mutableStateOf<String?>(null)
    var createdSessionId by mutableStateOf<String?>(null)
    var deleted by mutableStateOf(false)
    var failure by mutableStateOf<String?>(null)
    var acting by mutableStateOf(false)
        private set
    var stopping by mutableStateOf(false)
        private set
    var submittedApproval by mutableStateOf<ControlKey?>(null)
        private set
    var submittedQuestion by mutableStateOf<ControlKey?>(null)
        private set
    private var progress: QuestionProgress? = null

    fun question(key: ControlKey?): QuestionProgress? {
        if (progress?.key != key) progress = key?.let(::QuestionProgress)
        return progress
    }

    fun removeAttachment(uri: Uri) {
        attachments = attachments - uri
        uploaded.remove(uri)
    }

    suspend fun upload(endpoint: SessionEndpoint, images: List<Uri>) = images.map { uri ->
        uploaded[uri] ?: endpoint.uploadImage(uri, expectedHostKey = hostKey).also { uploaded[uri] = it }
    }

    fun clearDraft() {
        draft = ""
        attachments = emptyList()
        uploaded.clear()
    }

    fun act(action: suspend () -> Unit) {
        if (acting) return
        acting = true
        failure = null
        scope.launch {
            try {
                remoteAction({ failure = it }, action)
            } finally {
                acting = false
            }
        }
    }

    fun stop(endpoint: SessionEndpoint, sessionId: String) {
        if (stopping) return
        stopping = true
        scope.launch {
            try {
                remoteAction({ failure = it }) { endpoint.cancelSession(sessionId, expectedHostKey = hostKey) }
            } finally {
                stopping = false
            }
        }
    }

    fun approve(approval: PendingApproval, choice: ApprovalChoice, submit: suspend (String?) -> Unit) {
        if (submittedApproval == approval.controlKey) return
        act {
            submit(choice.optionId)
            submittedApproval = approval.controlKey
        }
    }

    fun answer(request: PendingUserQuestion, submit: suspend () -> Unit) {
        if (submittedQuestion == request.controlKey) return
        act {
            submit()
            submittedQuestion = request.controlKey
            if (progress?.key == request.controlKey) {
                progress?.custom?.clear()
                progress?.selections?.clear()
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SessionDetail(
    ui: ConversationState,
    layout: PaneLayoutSpec,
    pane: SupportingPaneState,
    sessionId: String,
    endpoint: SessionEndpoint,
    pluginActions: @Composable (() -> Unit) -> Unit,
    onQuick: (String) -> Unit,
    onReading: (Boolean) -> Unit,
    pluginFooter: @Composable () -> Unit = {},
    onMenu: () -> Unit,
    onNewSession: () -> Unit,
    onDeleted: () -> Unit,
    onOpenSession: (String) -> Unit,
    onRetry: (() -> Unit)?,
    onError: (String) -> Unit,
) {
    val connection by endpoint.state.collectAsState()
    val hostKey = ui.hostKey
    val state = connection.sessionState
    val session = state.sessions[sessionId]
    val runner = state.runners.firstOrNull { it.id == session?.runnerId }
    val running = session?.status == SessionStatus.Running
    val connected = connection.hostKey == hostKey && connection.phase == ConnectionPhase.CONNECTED
    val canEdit = connected && session != null && (!running || runner?.supportsSteer == true)
    val palette = TetherPalette
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val listState = rememberLazyListState()
    var menuOpen by remember { mutableStateOf(false) }
    var confirmingDeletion by remember { mutableStateOf(false) }
    val acting = ui.acting
    val stopping = ui.stopping
    var loadingTimeline by remember(sessionId, state.snapshotGeneration) { mutableStateOf(false) }
    var timelineError by remember(sessionId, state.snapshotGeneration) { mutableStateOf<String?>(null) }
    val picker = rememberLauncherForActivityResult(
        ActivityResultContracts.PickMultipleVisualMedia(PHOTO_LIMIT),
    ) { uris -> ui.attachments = (ui.attachments + uris).distinct().take(PHOTO_LIMIT) }

    LaunchedEffect(ui.failure) {
        ui.failure?.let { onError(it); ui.failure = null }
    }
    LaunchedEffect(ui.deleted) { if (ui.deleted) onDeleted() }

    suspend fun loadTimeline(older: Boolean) {
        if (loadingTimeline) return
        loadingTimeline = true
        timelineError = null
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
    val usage = state.usages[sessionId] ?: session?.usage
    val approval = state.approvals[sessionId]
    val question = state.questions[sessionId]
    val inspector = SupportingPaneTarget.SessionInspector(sessionId)
    val inspecting = pane.target == inspector
    val workspace = state.workspaces.firstOrNull { it.id == session?.workspaceId }
    val runnerText = runner?.displayName ?: session?.runnerId
    val model = usage?.model ?: session?.model
    var showContext by remember(sessionId) { mutableStateOf(false) }
    val controls: @Composable () -> Unit = { PendingControls(ui, connection, endpoint, sessionId) }
    val usageDetails: @Composable () -> Unit = {
        UsageDetails(usage, workspace?.name, model ?: runnerText, session?.permissionMode ?: state.permissionMode)
    }
    if (showContext) TetherSheet("会话上下文", { showContext = false }) { usageDetails() }
    Row(Modifier.fillMaxSize()) {
        ConversationViewport(Modifier.weight(1f).fillMaxSize(), pending = approval != null || question != null, content = { height ->
            ConversationHeader(
                title = session?.title?.ifBlank { "未命名会话" } ?: "会话",
                subtitle = listOfNotNull(workspace?.name, model ?: runnerText).joinToString(" · "),
                onMenu = onMenu,
                pendingCount = (state.pendingSessionIds - sessionId).size,
                online = connected,
                compactHeight = height.compact,
                onInspect = {
                    if (layout.windowClass != TetherWindowClass.Expanded) showContext = true
                    else if (inspecting) pane.close() else pane.open(inspector)
                },
            ) {
                TouchIconButton(onClick = onNewSession, enabled = connected) {
                    Box(Modifier.size(44.dp).background(palette.surfaceBg, CircleShape), contentAlignment = Alignment.Center) {
                        PluginIcon("compose", if (connected) palette.textPrimary else palette.textMuted, Modifier.size(19.dp), "新建会话")
                    }
                }
                Box {
                    TouchIconButton(onClick = { menuOpen = true }, modifier = Modifier.width(40.dp)) {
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
                            onClick = { menuOpen = false; ui.stop(endpoint, sessionId) },
                        )
                        DropdownMenuItem(
                            text = { Text("删除会话", color = if (connected && !acting) palette.statusErr else palette.textSecondary) },
                            enabled = connected && session != null && !acting,
                            onClick = { menuOpen = false; confirmingDeletion = true },
                        )
                    }
                }
            }
            Column(Modifier.weight(1f).widthIn(max = layout.readingWidth).fillMaxWidth()) {
                OtherPendingBanner(state, sessionId, onOpenSession, onQuick)
                ConnectionBanner(connection, onRetry)

                BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
                    val controlMaxHeight = controlViewportHeight(maxHeight)
                    Column(Modifier.fillMaxSize()) {
                        SessionTimeline(
                            onReading = onReading,
                            window = state.timeline?.takeIf { it.sessionId == sessionId },
                            listState = listState,
                            runnerId = session?.runnerId.orEmpty(),
                            plugins = state.plugins,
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
                                    .verticalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = if (height.compact) 3.dp else 8.dp),
                                verticalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                controls()
                            }
                        }
                    }
                }
            }
        }, composer = { height ->
            Column(Modifier.widthIn(max = layout.readingWidth).fillMaxWidth()) {
                if (height.showExtras) pluginFooter()
                ConversationComposer(
                    pluginActions = pluginActions,
                    height = height,
                    draft = ui.draft,
                    onDraft = { ui.draft = it },
                    placeholder = when {
                        !connected -> "主机连接已断开"
                        running && !canEdit -> "执行器暂不支持运行中插话"
                        running -> "运行中可随时插话…"
                        else -> "输入指令…"
                    },
                    enabled = canEdit && !acting,
                    sending = acting,
                    attachments = ui.attachments,
                    onRemove = ui::removeAttachment,
                    onAttach = if (runner?.supportsImages == true) {
                        { picker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) }
                    } else null,
                    onStop = if (running) ({ ui.stop(endpoint, sessionId) }) else null,
                    stopEnabled = connected && !stopping,
                    onSend = if (!running || runner?.supportsSteer == true) {
                        {
                            val prompt = ui.draft.trim()
                            val images = ui.attachments
                            ui.act {
                                val remoteImages = ui.upload(endpoint, images)
                                if (running) endpoint.submitFollowUp(sessionId, prompt, remoteImages, expectedHostKey = hostKey)
                                else endpoint.sendPrompt(sessionId, prompt, remoteImages, expectedHostKey = hostKey)
                                ui.clearDraft()
                            }
                        }
                    } else null,
                )
            }
        })
        if (inspecting && layout.windowClass == TetherWindowClass.Expanded) {
            val inspectorBody: @Composable () -> Unit = {
                Column(Modifier.fillMaxWidth().background(palette.surfaceBg).padding(horizontal = 16.dp)) {
                    Row(Modifier.fillMaxWidth().heightIn(min = 60.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text("上下文与用量", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                        TouchIconButton(onClick = { pane.close() }) { Icon(Icons.Filled.Close, "关闭辅助栏") }
                    }
                    Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(vertical = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        usageDetails()
                        controls()
                    }
                }
            }
            if (layout.supportingPlacement == SupportingPanePlacement.Docked) {
                Box(Modifier.width(layout.rightWidth).fillMaxHeight().background(palette.surfaceBg)
                    .padding(horizontal = 1.dp)) { inspectorBody() }
            } else {
                TetherSheet("上下文与用量", { pane.close() }) {
                    usageDetails()
                    controls()
                }
            }
        }
    }

    if (confirmingDeletion) {
        AlertDialog(
            onDismissRequest = { confirmingDeletion = false },
            title = { Text("删除会话？") },
            text = { Text("此会话及其 Tether 记录将从 Mac 移除。") },
            confirmButton = {
                ActionPill("删除", background = palette.errorSoft, foreground = palette.errorText, minHeight = 44.dp,
                    enabled = connected && !acting,
                    onClick = {
                        confirmingDeletion = false
                        ui.act {
                            endpoint.deleteSession(sessionId, expectedHostKey = hostKey)
                            ui.deleted = true
                        }
                    },
                )
            },
            dismissButton = { ActionPill("取消", minHeight = 44.dp) { confirmingDeletion = false } },
        )
    }
}

internal data class ConversationHeight(
    val compact: Boolean,
    val minBodyHeight: Dp,
    val draftLines: Int,
) {
    val draftMaxHeight get() = when (draftLines) {
        1 -> 48.dp
        4 -> 112.dp
        else -> 128.dp
    }
    val showExtras get() = !compact
    fun bodyHeight(remaining: Dp) = maxOf(remaining, minBodyHeight)
}

// 高度已经扣除安全区和 IME。保留主内容和待处理卡各自可滚动的视口。
internal fun conversationHeight(available: Dp, imeVisible: Boolean, pending: Boolean): ConversationHeight {
    val compact = imeVisible || available < (if (pending) 620.dp else 540.dp)
    val headerAndBanners = if (compact) 50.dp else 64.dp + 60.dp + 60.dp
    val body = if (pending) 192.dp else 96.dp
    // 键盘弹起后若仍有足够空间，允许普通草稿增长；待处理卡保留原先的输入高度预算。
    val lines = when {
        compact && (pending || available < 380.dp) -> 1
        pending -> 4
        else -> 5
    }
    return ConversationHeight(compact, headerAndBanners + body, lines)
}

@Composable
internal fun ConversationViewport(
    modifier: Modifier,
    pending: Boolean = false,
    content: @Composable ColumnScope.(ConversationHeight) -> Unit,
    composer: @Composable (ConversationHeight) -> Unit,
) {
    BoxWithConstraints(modifier.padding(bottom = LocalFloatingDockInset.current)) {
        val spec = conversationHeight(maxHeight, WindowInsets.ime.getBottom(LocalDensity.current) > 0, pending)
        // 极小分屏不足一行操作加一行正文时，从底部开始并允许滚到顶部。
        val overflow = rememberScrollState()
        val frame = if (maxHeight < 104.dp) Modifier.verticalScroll(overflow, reverseScrolling = true).height(104.dp)
            else Modifier
        Column(Modifier.fillMaxSize().then(frame), horizontalAlignment = Alignment.CenterHorizontally) {
            // 先量输入卡，再分配剩余空间。滚动容器内显式给出有限高度，避免 LazyColumn 无界。
            BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
                Column(
                    Modifier.fillMaxSize().verticalScroll(rememberScrollState(), reverseScrolling = true)
                        .height(spec.bodyHeight(maxHeight)),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) { content(spec) }
            }
            composer(spec)
        }
    }
}

internal fun controlViewportHeight(available: Dp): Dp = minOf(available, maxOf(80.dp, available * 0.58f))

internal val PermissionMode.displayLabel: String
    get() = when (this) {
        PermissionMode.CliDefault -> "跟随 CLI 原生"
        PermissionMode.ReadOnly -> "只读"
        PermissionMode.AutoExecute -> "自动执行"
        PermissionMode.FullAccess -> "完全访问"
    }

@Composable
internal fun ConversationHeader(
    title: String,
    onMenu: (() -> Unit)?,
    pendingCount: Int,
    subtitle: String = "",
    online: Boolean = false,
    onInspect: (() -> Unit)? = null,
    compactHeight: Boolean = false,
    actions: @Composable () -> Unit = {},
) {
    val palette = TetherPalette
    CenterAlignedTopAppBar(
        modifier = Modifier.height(if (compactHeight) 50.dp else 56.dp),
        colors = TopAppBarDefaults.centerAlignedTopAppBarColors(containerColor = palette.canvasBg),
        windowInsets = WindowInsets(0),
        navigationIcon = {
            if (onMenu != null) TouchIconButton(onMenu) {
                BadgedBox(badge = { PendingBadge(pendingCount) }) {
                    PluginIcon("panel-left", palette.textPrimary, Modifier.size(21.dp), "打开侧栏")
                }
            }
        },
        title = {
            val inspect = if (onInspect != null) Modifier.clip(RoundedCornerShape(12.dp))
                .clickable(role = Role.Button, onClickLabel = "会话上下文", onClick = onInspect) else Modifier
            Column(inspect.heightIn(min = 48.dp).padding(horizontal = 4.dp),
                horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.Center) {
                Text(title, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (subtitle.isNotBlank()) Row(verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                    StatusDot(if (online) palette.online else palette.textMuted)
                    Text(subtitle, Modifier.weight(1f, fill = false), style = MaterialTheme.typography.labelMedium,
                        color = palette.textSecondary, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (onInspect != null) PluginIcon("chevron-down", palette.textSecondary, Modifier.size(12.dp))
                }
            }
        },
        actions = { actions() },
    )
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun UsageDetails(usage: SessionUsage?, workspace: String?, model: String?, permission: PermissionMode) {
    val palette = TetherPalette
    Column(Modifier.fillMaxWidth().background(palette.canvasBg, RoundedCornerShape(18.dp)).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        val context = usage?.context
        val capacity = context?.windowTokens?.takeIf { it > 0 }
        if (context != null) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                val count = "%,d".format(context.usedTokens) + (capacity?.let { " / " + "%,d".format(it) } ?: "")
                Text("$count Tokens", Modifier.weight(1f), style = MaterialTheme.typography.titleSmall)
                if (capacity != null) Text("${(100.0 * context.usedTokens / capacity).roundToInt()}%",
                    style = MaterialTheme.typography.titleMedium, color = palette.button)
            }
            if (capacity != null) LinearProgressIndicator(
                progress = { (context.usedTokens.toFloat() / capacity).coerceIn(0f, 1f) },
                modifier = Modifier.fillMaxWidth().height(8.dp).clip(CircleShape),
                color = palette.mint, trackColor = palette.insetBg, drawStopIndicator = {},
            )
        } else Text("暂无上下文用量", color = palette.textSecondary, style = MaterialTheme.typography.bodyMedium)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            listOf("folder" to workspace, "layers" to model, "shield" to permission.displayLabel).forEach { (icon, value) ->
                if (!value.isNullOrBlank()) Row(Modifier.background(palette.surfaceBg, CircleShape).padding(10.dp, 7.dp),
                    horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    PluginIcon(icon, palette.button, Modifier.size(15.dp))
                    Text(value, style = MaterialTheme.typography.labelMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
            }
        }
    }
    val turn = usage?.lastTurn
    val total = usage?.sessionTotal
    if (turn == null && total == null) return
    Column(Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Row(Modifier.fillMaxWidth()) {
            listOf("Token", "本轮用量", "会话累计").forEachIndexed { index, label ->
                Text(label, Modifier.weight(1f), style = MaterialTheme.typography.titleSmall,
                    textAlign = if (index == 0) TextAlign.Start else TextAlign.End)
            }
        }
        @Composable fun metric(label: String, value: (TokenBreakdown) -> Long?) {
            val values = listOf(turn?.let(value), total?.let(value))
            if (values.all { it == null }) return
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
                values.forEach { count ->
                    Text(count?.let { "%,d".format(it) } ?: "—", Modifier.weight(1f),
                        style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace,
                        textAlign = TextAlign.End)
                }
            }
        }
        metric("输入", TokenBreakdown::inputTokens)
        metric("输出", TokenBreakdown::outputTokens)
        metric("缓存命中", TokenBreakdown::cachedInputTokens)
        metric("命中率 (%)") { tokens ->
            val input = tokens.inputTokens?.takeIf { it > 0 }
            if (input != null) tokens.cachedInputTokens?.let { (100.0 * it / input).coerceIn(0.0, 100.0).roundToInt().toLong() }
            else null
        }
        metric("缓存写入", TokenBreakdown::cacheWriteTokens)
        metric("推理", TokenBreakdown::reasoningTokens)
        metric("合计", TokenBreakdown::totalTokens)
    }
}

@Composable
internal fun OtherPendingBanner(state: SessionState, currentId: String?, onOpen: (String) -> Unit, onQuick: (String) -> Unit) {
    val otherIds = state.pendingSessionIds - currentId
    val targetId = otherIds.maxByOrNull { state.sessions[it]?.displayTimestamp ?: 0L } ?: return
    val request = state.approvals[targetId]?.controlKey to state.questions[targetId]?.controlKey
    var hidden by remember(targetId, request) { mutableStateOf(false) }
    if (hidden) return
    val palette = TetherPalette
    val workspace = state.workspaces.firstOrNull { it.id == state.sessions[targetId]?.workspaceId }
    val label = workspace?.name ?: state.sessions[targetId]?.title?.takeIf(String::isNotBlank) ?: "其他会话"
    val prompt = when {
        targetId in state.approvals && targetId in state.questions -> "待审批与回答"
        targetId in state.approvals -> "待审批命令"
        else -> "待回答问题"
    }
    Box(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp), contentAlignment = Alignment.Center) {
        Row(Modifier.clip(CircleShape).background(palette.warnSoft).horizontalAction(request) { hidden = true }
            .clickable(role = Role.Button, onClickLabel = "进入待处理会话") { onOpen(targetId) }
            .padding(start = 12.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
            BreathingDot(if (palette.dark) palette.warnText else Color(0xFFF59B16))
            Text("$label · $prompt", Modifier.weight(1f, fill = false), color = palette.warnText,
                style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            PluginIcon("chevron-right", palette.warnText, Modifier.size(13.dp))
            ActionPill("快批", background = palette.surfaceBg, foreground = palette.warnText,
                minHeight = 30.dp) { onQuick(targetId) }
        }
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
        Modifier.fillMaxWidth().background(palette.railBg).heightIn(min = 34.dp, max = 60.dp)
            .verticalScroll(rememberScrollState()).padding(horizontal = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
        if (connection.phase == ConnectionPhase.ERROR && onRetry != null) ActionPill("重试", onClick = onRetry)
    }
}

@Composable
internal fun ConversationComposer(
    height: ConversationHeight,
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
    pluginActions: @Composable (() -> Unit) -> Unit = {},
) {
    val palette = TetherPalette
    val shape = RoundedCornerShape(26.dp)
    val editable = enabled && !sending
    val canSend = editable && onSend != null && (draft.isNotBlank() || attachments.isNotEmpty())
    var attachmentMenu by remember { mutableStateOf(false) }
    val compact = height.compact
    if (attachmentMenu) TetherSheet("添加到对话", { attachmentMenu = false }) {
        if (onAttach != null) SheetOption("选择图片 · ${attachments.size}/$PHOTO_LIMIT", "image",
            enabled = editable && attachments.size < PHOTO_LIMIT) {
            attachmentMenu = false
            onAttach()
        }
        Text("常用指令", style = MaterialTheme.typography.labelMedium, color = palette.textSecondary)
        commonCommands.forEach { command ->
            SheetOption(command, "zap", enabled = editable) {
                onDraft(listOf(draft, command).filter(String::isNotBlank).joinToString("\n"))
                attachmentMenu = false
            }
        }
        pluginActions { attachmentMenu = false }
    }
    Column(Modifier.fillMaxWidth().padding(horizontal = if (compact) 8.dp else 12.dp, vertical = 4.dp)) {
        Column(
            Modifier.fillMaxWidth().shadow(6.dp, shape, spotColor = Color.Black.copy(0.07f), ambientColor = Color.Black.copy(0.05f))
                .background(palette.surfaceBg).padding(4.dp),
        ) {
            if (attachments.isNotEmpty()) AttachmentChips(attachments, onRemove.takeUnless { sending })
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                TouchIconButton({ attachmentMenu = true }) {
                    Box(Modifier.size(44.dp).background(if (palette.dark) palette.insetBg else palette.canvasBg, CircleShape),
                        contentAlignment = Alignment.Center) {
                        PluginIcon("plus", palette.textSecondary, Modifier.size(20.dp), "图片、指令与插件")
                    }
                }
                BasicTextField(
                    value = draft,
                    onValueChange = onDraft,
                    enabled = editable,
                    textStyle = MaterialTheme.typography.bodyLarge.copy(color = palette.textPrimary),
                    minLines = 1,
                    maxLines = height.draftLines,
                    cursorBrush = SolidColor(palette.button),
                    modifier = Modifier.weight(1f).heightIn(min = 48.dp, max = height.draftMaxHeight),
                    decorationBox = { inputField ->
                        Box(Modifier.fillMaxWidth().padding(start = 9.dp,
                            end = 4.dp, top = 8.dp, bottom = 8.dp), contentAlignment = Alignment.CenterStart) {
                            if (draft.isEmpty()) Text(placeholder, style = MaterialTheme.typography.bodyMedium,
                                color = palette.textSecondary, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            inputField()
                        }
                    },
                )
                if (onStop != null) {
                    TouchIconButton(onClick = onStop, enabled = stopEnabled) {
                        Box(Modifier.size(44.dp).background(palette.errorSoft, CircleShape)
                            .semantics { contentDescription = "停止会话" }, contentAlignment = Alignment.Center) {
                            Box(Modifier.size(12.dp).background(if (stopEnabled) palette.statusErr else palette.textMuted,
                                RoundedCornerShape(3.dp)))
                        }
                    }
                    if (onSend != null) {
                        Spacer(Modifier.width(6.dp))
                        ActionPill("插话", background = palette.button, foreground = palette.accentFg, enabled = canSend,
                            minHeight = 48.dp, onClick = onSend)
                    }
                } else TouchIconButton(enabled = canSend, onClick = { onSend?.invoke() }) {
                    Box(Modifier.size(46.dp).background(if (canSend) palette.button else palette.insetBg, CircleShape),
                        contentAlignment = Alignment.Center) {
                        if (sending) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                        else PluginIcon("arrow-up", if (canSend) palette.accentFg else palette.textMuted,
                            Modifier.size(21.dp), "发送")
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
    swipe: Boolean,
    sessionLink: (@Composable () -> Unit)?,
    onDecision: (ApprovalChoice) -> Unit,
) {
    val palette = LocalTetherPalette.current
    var expanded by rememberSaveable(approval.requestId, approval.approvalId) { mutableStateOf(!swipe) }
    val gesture = if (swipe && enabled) Modifier.horizontalAction(approval.controlKey) { delta ->
        val reject = swipeDecision(approval, delta)
        if (reject == null) expanded = true else onDecision(reject)
    } else Modifier
    PendingControlCard(gesture) {
        Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).clickable { expanded = !expanded }
            .heightIn(min = 44.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            PluginIcon("shield", palette.warnText, Modifier.size(19.dp))
            Text(approval.title.ifBlank { "命令审批" }, style = MaterialTheme.typography.titleSmall,
                color = palette.warnText, modifier = Modifier.weight(1f))
            StatusPill("待审批", palette.warnText)
            PluginIcon(if (expanded) "chevron-up" else "chevron-down", palette.textSecondary,
                Modifier.size(16.dp), if (expanded) "收起" else "展开")
        }
        sessionLink?.invoke()
        if (!expanded && !swipe) return@PendingControlCard
        approval.detail?.takeIf(String::isNotBlank)?.let {
            if (expanded) CodeBlock(it, modifier = Modifier.padding(vertical = 6.dp))
            else Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(palette.terminalBg)
                .clickable { expanded = true }.padding(12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                PluginIcon("square-terminal", palette.terminalText, Modifier.size(16.dp))
                Text(it, color = palette.terminalText, fontFamily = FontFamily.Monospace,
                    style = MaterialTheme.typography.bodySmall, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
        }
        if (swipe && !expanded) Text("左滑拒绝 · 右滑或点按展开审批选项", Modifier.padding(top = 8.dp),
            style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
        FlowRow(Modifier.fillMaxWidth().padding(top = 8.dp), maxItemsInEachRow = 3,
            horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            for (choice in approvalChoices(approval)) {
                if (!expanded && swipe && choice.optionId != null) continue
                // 仅决定视觉层级。保留主机文案、全部真实选项和独立的 null 拒绝。
                val once = choice.allow && choice.label in listOf("允许一次", "允许本次", "本轮允许", "Allow once", "Run once")
                val (bg, fg) = when {
                    !choice.allow -> palette.errorSoft to palette.errorText
                    once -> palette.button to palette.accentFg
                    else -> palette.insetBg to palette.textPrimary
                }
                ActionPill(choice.label, Modifier.weight(1f), background = bg, foreground = fg,
                    enabled = enabled, minHeight = 48.dp) { onDecision(choice) }
            }
            if (!expanded && swipe) {
                ActionPill("查看选项", Modifier.weight(1f), background = palette.button,
                    foreground = palette.accentFg, minHeight = 48.dp) { expanded = true }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun QuestionCard(
    request: PendingUserQuestion,
    progress: QuestionProgress,
    sessionLink: (@Composable () -> Unit)?,
    enabled: Boolean,
    onAnswer: (List<UserQuestionAnswer>?) -> Unit,
) {
    val palette = LocalTetherPalette.current
    val page = progress.page
    val selections = progress.selections
    val custom = progress.custom
    val question = request.questions.getOrNull(page)
    val selected = question?.let { selections[it.id] }.orEmpty()
    val customText = question?.let { custom[it.id] }.orEmpty()
    val firstPage = page == 0
    val lastPage = page >= request.questions.lastIndex
    var expanded by remember(request.controlKey) { mutableStateOf(true) }
    PendingControlCard {
        Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).clickable { expanded = !expanded }
            .heightIn(min = 44.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            PluginIcon("circle-help", palette.button, Modifier.size(18.dp))
            Text(question?.header?.takeIf(String::isNotBlank) ?: "待回答", color = palette.button,
                style = MaterialTheme.typography.titleSmall, modifier = Modifier.weight(1f))
            if (request.questions.size > 1) {
                Text("${page + 1} / ${request.questions.size}", style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
            }
            PluginIcon(if (expanded) "chevron-up" else "chevron-down", palette.textSecondary,
                Modifier.size(16.dp), if (expanded) "收起" else "展开")
        }
        sessionLink?.invoke()
        if (!expanded) return@PendingControlCard
        if (firstPage) {
            request.message?.takeIf { it.isNotBlank() && it != question?.prompt }?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, color = palette.textSecondary, modifier = Modifier.padding(top = 6.dp))
            }
        }
        if (question != null) {
            Text(question.prompt, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(top = 4.dp, bottom = 2.dp))
            Column(if (question.multiSelect) Modifier else Modifier.selectableGroup(),
                verticalArrangement = Arrangement.spacedBy(6.dp)) {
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
                        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp))
                            .background(if (checked) palette.button else palette.insetBg)
                            .then(selection).heightIn(min = 48.dp).padding(horizontal = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        if (question.multiSelect) Checkbox(checked, onCheckedChange = null, enabled = enabled,
                            colors = CheckboxDefaults.colors(checkedColor = palette.accentFg, checkmarkColor = palette.button))
                        Column(Modifier.weight(1f).padding(vertical = 6.dp)) {
                            Text(option.label, style = MaterialTheme.typography.bodyMedium,
                                color = if (checked) palette.accentFg else palette.textPrimary)
                            option.description?.takeIf { it.isNotBlank() }?.let {
                                Text(it, style = MaterialTheme.typography.bodySmall,
                                    color = if (checked) palette.accentFg else palette.textSecondary)
                            }
                        }
                        if (checked && !question.multiSelect) PluginIcon("check", palette.accentFg)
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
                    placeholder = { Text(if (question.options.isEmpty()) "输入回答" else "或输入自定义答案") },
                    shape = RoundedCornerShape(12.dp),
                    colors = OutlinedTextFieldDefaults.colors(
                        unfocusedContainerColor = palette.canvasBg, focusedContainerColor = palette.canvasBg,
                        unfocusedBorderColor = Color.Transparent, focusedBorderColor = palette.button,
                    ),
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
            horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            ActionPill("跳过", enabled = enabled, minHeight = 48.dp) { onAnswer(null) }
            if (!firstPage) ActionPill("上一题", enabled = enabled, minHeight = 48.dp) { progress.page-- }
            if (question != null) {
                ActionPill(if (lastPage) "提交回答" else "下一题", Modifier.weight(1f),
                    background = palette.button, foreground = palette.accentFg, minHeight = 48.dp,
                    onClick = {
                        if (lastPage) {
                            onAnswer(request.questions.map {
                                UserQuestionAnswer(it.id, selections[it.id].orEmpty(), custom[it.id]?.takeIf(String::isNotBlank))
                            })
                        } else {
                            progress.page++
                        }
                    },
                    enabled = enabled && (selected.isNotEmpty() || customText.isNotBlank()),
                )
            }
        }
    }
}

@Composable
private fun PendingControlCard(modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    TetherCard(modifier, padding = PaddingValues(14.dp, 10.dp)) { content() }
}

@Composable
internal fun AttachmentChips(attachments: List<Uri>, onRemove: ((Uri) -> Unit)?) {
    if (attachments.isEmpty()) return
    Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        attachments.forEachIndexed { index, uri ->
            val resolver = LocalContext.current.contentResolver
            val thumbnail by produceState<android.graphics.Bitmap?>(null, uri) {
                value = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                    runCatching {
                        resolver.openInputStream(uri)?.use {
                            android.graphics.BitmapFactory.decodeStream(it, null,
                                android.graphics.BitmapFactory.Options().apply { inSampleSize = 16 })
                        }
                    }.getOrNull()
                }
            }
            InputChip(
                leadingIcon = { thumbnail?.let { Image(it.asImageBitmap(), null, Modifier.size(32.dp)) } },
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

@Composable
internal fun PendingControls(
    ui: ConversationState, connection: EndpointState, endpoint: SessionEndpoint, sessionId: String,
    approvalVisible: Boolean = true, questionVisible: Boolean = true, swipe: Boolean = false,
    sessionLink: (@Composable () -> Unit)? = null,
) {
    val hostKey = ui.hostKey
    val connected = connection.hostKey == hostKey && connection.phase == ConnectionPhase.CONNECTED
    val approval = connection.sessionState.approvals[sessionId].takeIf { approvalVisible }
    val question = connection.sessionState.questions[sessionId].takeIf { questionVisible }
    val progress = if (questionVisible) ui.question(question?.controlKey) else null
    approval?.let { item ->
        ApprovalCard(item, connected && !ui.acting && ui.submittedApproval != item.controlKey, swipe, sessionLink) { choice ->
            ui.approve(item, choice) { id ->
                check(endpoint.state.value.sessionState.approvals[sessionId]?.controlKey == item.controlKey) { "审批已失效" }
                endpoint.respondApproval(sessionId, item.approvalId, id, expectedHostKey = hostKey)
            }
        }
    }
    if (question != null && progress != null) {
        // 密答不进入 Compose 的 savedInstanceState，包括输入法编辑状态。
        CompositionLocalProvider(LocalSaveableStateRegistry provides null) {
            QuestionCard(question, progress, sessionLink, connected && !ui.acting && ui.submittedQuestion != question.controlKey) { answers ->
                ui.answer(question) {
                    check(endpoint.state.value.sessionState.questions[sessionId]?.controlKey == question.controlKey) { "问题已失效" }
                    endpoint.answerQuestion(sessionId, question.questionId, answers, expectedHostKey = hostKey)
                }
            }
        }
    }
}

internal fun swipeDecision(item: PendingApproval, delta: Float): ApprovalChoice? =
    if (delta < 0) approvalChoices(item).single { it.optionId == null } else null
