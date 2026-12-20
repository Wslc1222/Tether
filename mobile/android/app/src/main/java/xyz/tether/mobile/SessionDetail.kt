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
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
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
import androidx.compose.foundation.shape.CircleShape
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
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.InputChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.saveable.LocalSaveableStateRegistry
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
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.Dp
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
    val progress = ui.question(question?.controlKey)
    val inspector = SupportingPaneTarget.SessionInspector(sessionId)
    val inspecting = pane.target == inspector
    val toggleInspector: (() -> Unit)? = if (layout.windowClass == TetherWindowClass.Expanded) {
        { if (inspecting) pane.close() else pane.open(inspector) }
    } else null
    val controls: @Composable () -> Unit = {
        approval?.let { item ->
            ApprovalCard(item, connected && !ui.acting && ui.submittedApproval != item.controlKey) { choice ->
                ui.approve(item, choice) { id ->
                    endpoint.respondApproval(sessionId, item.approvalId, id, expectedHostKey = hostKey)
                }
            }
        }
        if (question != null && progress != null) {
            // 密答不进入 Compose 的 savedInstanceState，包括输入法编辑状态。
            CompositionLocalProvider(LocalSaveableStateRegistry provides null) {
                QuestionCard(question, progress, connected && !ui.acting && ui.submittedQuestion != question.controlKey) { answers ->
                    ui.answer(question) {
                        endpoint.answerQuestion(sessionId, question.questionId, answers, expectedHostKey = hostKey)
                    }
                }
            }
        }
    }
    val inspectContent: @Composable () -> Unit = {
        UsageDetails(usage, state.permissionMode)
        controls()
    }
    Row(Modifier.fillMaxSize().imePadding()) {
        val model = usage?.model ?: session?.model
        ConversationViewport(Modifier.weight(1f).fillMaxSize(), pending = approval != null || question != null, content = { height ->
            val workspace = state.workspaces.firstOrNull { it.id == session?.workspaceId }
            val runnerText = runner?.displayName ?: session?.runnerId
            ConversationHeader(
                title = session?.title?.ifBlank { "未命名会话" } ?: "会话",
                subtitle = listOfNotNull(workspace?.name, runnerText).joinToString(" · "),
                onMenu = onMenu,
                pendingCount = (state.pendingSessionIds - sessionId).size,
                usage = usage,
                permission = state.permissionMode,
                compactHeight = height.compact,
                onInspect = toggleInspector,
            ) {
                pluginActions()
                if (toggleInspector != null) {
                    TouchIconButton(onClick = toggleInspector, modifier = Modifier.width(40.dp)) {
                        PluginIcon("panel-right", if (inspecting) palette.accent else palette.textSecondary,
                            Modifier.size(22.dp), "上下文与用量")
                    }
                }
                TouchIconButton(onClick = onNewSession, enabled = connected, modifier = Modifier.width(40.dp)) {
                    Icon(Icons.Filled.Add, "新建会话", Modifier.size(21.dp), palette.textPrimary)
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
                if (height.showExtras) OtherPendingBanner(state, sessionId, onOpenSession)
                ConnectionBanner(connection, onRetry)

                BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
                    val controlMaxHeight = controlViewportHeight(maxHeight)
                    Column(Modifier.fillMaxSize()) {
                        SessionTimeline(
                            window = state.timeline?.takeIf { it.sessionId == sessionId },
                            listState = listState,
                            runnerId = session?.runnerId.orEmpty(),
                            runner = runner,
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
                    hostName = connection.hostInfo?.hostName,
                    metadata = listOfNotNull(if (connected) "已连接" else "未连接",
                        connection.rttMs?.takeIf { connected }?.let { "$it ms" }, model).joinToString(" · "),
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
                        verticalArrangement = Arrangement.spacedBy(12.dp)) { inspectContent() }
                }
            }
            if (layout.supportingPlacement == SupportingPanePlacement.Docked) {
                Box(Modifier.width(layout.rightWidth).fillMaxHeight().background(palette.surfaceBg)
                    .border(1.dp, palette.hairline).padding(horizontal = 1.dp)) { inspectorBody() }
            } else {
                ModalBottomSheet(onDismissRequest = { pane.close() }, containerColor = palette.surfaceBg) {
                    inspectorBody()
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
                TextButton(
                    enabled = connected && !acting,
                    onClick = {
                        confirmingDeletion = false
                        ui.act {
                            endpoint.deleteSession(sessionId, expectedHostKey = hostKey)
                            ui.deleted = true
                        }
                    },
                ) { Text("删除", color = palette.statusErr) }
            },
            dismissButton = { TextButton(onClick = { confirmingDeletion = false }) { Text("取消") } },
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
    BoxWithConstraints(modifier) {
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

private fun compactTokens(amount: Long): String = when {
    amount < 1_000 -> amount.toString()
    amount < 1_000_000 -> "${(amount / 1000.0).roundToInt()}K"
    else -> "%.1fM".format(amount / 1_000_000.0)
}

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
    onMenu: () -> Unit,
    pendingCount: Int,
    subtitle: String = "",
    usage: SessionUsage? = null,
    permission: PermissionMode? = null,
    onInspect: (() -> Unit)? = null,
    compactHeight: Boolean = false,
    actions: @Composable () -> Unit = {},
) {
    val palette = TetherPalette
    var showingUsage by remember { mutableStateOf(false) }
    val context = usage?.context
    val window = context?.windowTokens?.takeIf { it > 0 }
    val expanded = LocalWindowClass.current == TetherWindowClass.Expanded
    val popover = !expanded && (usage != null || permission != null)
    val showSubtitle = !compactHeight && (permission != null || subtitle.isNotBlank() || context != null)
    val detailsAction = if (popover || onInspect != null) Modifier.clickable(
        role = Role.Button, onClickLabel = "查看上下文、用量与全局权限",
        onClick = onInspect ?: { showingUsage = true },
    ) else Modifier
    LaunchedEffect(popover) { if (!popover) showingUsage = false }
    Column(Modifier.fillMaxWidth().background(palette.railBg)) {
        Box(Modifier.fillMaxWidth().then(detailsAction)) {
            Row(
                Modifier.fillMaxWidth().heightIn(min = if (compactHeight || showSubtitle) 48.dp else 54.dp)
                    .padding(horizontal = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                TouchIconButton(onClick = onMenu, modifier = Modifier.width(42.dp)) {
                    BadgedBox(badge = { PendingBadge(pendingCount) }) {
                        Icon(Icons.Filled.Menu, if (expanded) "切换会话栏" else "工作区抽屉", Modifier.size(21.dp), palette.textPrimary)
                    }
                }
                Box(
                    Modifier.weight(1f).heightIn(min = 48.dp),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    Text(title, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    DropdownMenu(showingUsage && popover, { showingUsage = false }, modifier = Modifier.widthIn(max = 340.dp)) {
                        Column(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            Text("上下文与用量", style = MaterialTheme.typography.titleMedium)
                            UsageDetails(usage, permission)
                        }
                    }
                }
                actions()
            }
            if (showSubtitle) {
                // 副标题延伸至动作图标下方，给工作区、执行器和用量留出整行宽度。
                val summary = listOfNotNull(
                    subtitle.takeIf(String::isNotBlank),
                    context?.let { listOfNotNull(compactTokens(it.usedTokens), window?.let(::compactTokens)).joinToString("/") },
                ).joinToString(" · ")
                val titleHeight = with(LocalDensity.current) { MaterialTheme.typography.titleMedium.lineHeight.toDp() }
                val subtitleTop = maxOf(38.dp, 26.dp + titleHeight / 2)
                Row(Modifier.fillMaxWidth().padding(start = 46.dp, end = 8.dp, top = subtitleTop, bottom = 4.dp),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (summary.isNotBlank()) Text(summary, Modifier.weight(1f, fill = false),
                        style = MaterialTheme.typography.labelSmall, color = palette.textSecondary,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (permission != null) Text(permission.displayLabel,
                        Modifier.background(palette.accentSoft, RoundedCornerShape(5.dp)).padding(horizontal = 5.dp, vertical = 1.dp),
                        style = MaterialTheme.typography.labelSmall, color = palette.accent, maxLines = 1)
                }
            }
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
private fun UsageDetails(usage: SessionUsage?, permission: PermissionMode?) {
    val palette = TetherPalette
    if (permission != null) {
        Text("Mac 全局默认权限 · ${permission.displayLabel}", style = MaterialTheme.typography.titleSmall, color = palette.accent)
        Text("适用于此 Mac 新发起的执行器请求", style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
    }
    if (usage == null) Text("暂无用量数据", style = MaterialTheme.typography.bodyMedium, color = palette.textSecondary)
    usage?.context?.let { context ->
        val capacity = context.windowTokens?.takeIf { it > 0 }?.let { " / " + "%,d".format(it) }.orEmpty()
        Text("上下文用量", style = MaterialTheme.typography.titleSmall)
        Text("%,d".format(context.usedTokens) + capacity + " tokens", fontFamily = FontFamily.Monospace,
            style = MaterialTheme.typography.bodyMedium, color = palette.accent)
    }
    for ((title, tokens) in listOf("本轮用量" to usage?.lastTurn, "会话累计" to usage?.sessionTotal)) {
        if (tokens == null) continue
        HorizontalDivider(color = palette.hairline)
        Text(title, style = MaterialTheme.typography.titleSmall)
        val input = tokens.inputTokens?.takeIf { it > 0 }
        val cached = tokens.cachedInputTokens
        val hit = if (input != null && cached != null) " · ${(100.0 * cached / input).coerceIn(0.0, 100.0).roundToInt()}%" else ""
        val rows = listOf(
            Triple("输入", tokens.inputTokens, ""),
            Triple("输出", tokens.outputTokens, ""),
            Triple("缓存命中", cached, hit),
            Triple("缓存写入", tokens.cacheWriteTokens, ""),
            Triple("推理", tokens.reasoningTokens, ""),
            Triple("合计", tokens.totalTokens, ""),
        )
        for ((label, count, suffix) in rows) {
            if (count == null) continue
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Text(label, style = MaterialTheme.typography.bodyMedium, color = palette.textSecondary)
                Text("%,d".format(count) + suffix,
                    style = MaterialTheme.typography.bodyMedium, fontFamily = FontFamily.Monospace)
            }
        }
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
            .background(palette.warnSoft).border(1.dp, palette.statusWarn.copy(alpha = 0.31f), shape)
            .clickable(role = Role.Button) { onOpen(targetId) }.heightIn(min = 48.dp).padding(horizontal = 9.dp),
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
        Modifier.fillMaxWidth().background(palette.railBg).heightIn(min = 34.dp, max = 60.dp)
            .verticalScroll(rememberScrollState()).padding(horizontal = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
        if (connection.phase == ConnectionPhase.ERROR && onRetry != null) TextButton(onClick = onRetry) { Text("重试") }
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
    hostName: String? = null,
    metadata: String? = null,
) {
    val palette = TetherPalette
    val shape = RoundedCornerShape(16.dp)
    val editable = enabled && !sending
    val canSend = editable && onSend != null && (draft.isNotBlank() || attachments.isNotEmpty())
    var attachmentMenu by remember { mutableStateOf(false) }
    val compact = height.compact
    val attachmentAction: @Composable () -> Unit = {
        if (onAttach != null) Box {
            val manage = compact && attachments.isNotEmpty()
            val available = editable && (manage || attachments.size < PHOTO_LIMIT)
            TouchIconButton(
                enabled = available,
                onClick = { if (manage) attachmentMenu = true else onAttach() },
            ) {
                BadgedBox(badge = { if (manage) PendingBadge(attachments.size) }) {
                    Box(Modifier.size(36.dp), contentAlignment = Alignment.Center) {
                        PluginIcon("paperclip", if (available) palette.textSecondary else palette.textMuted,
                            Modifier.size(21.dp), if (manage) "管理截图" else "添加截图")
                    }
                }
            }
            DropdownMenu(attachmentMenu && manage, { attachmentMenu = false }) {
                DropdownMenuItem(
                    text = { Text("添加截图") },
                    enabled = editable && attachments.size < PHOTO_LIMIT,
                    onClick = { attachmentMenu = false; onAttach() },
                )
                attachments.forEachIndexed { index, uri ->
                    DropdownMenuItem(
                        text = { Text("移除截图 ${index + 1}") },
                        enabled = !sending,
                        onClick = { attachmentMenu = false; onRemove(uri) },
                    )
                }
            }
        }
    }
    Column(Modifier.fillMaxWidth().padding(horizontal = if (compact) 8.dp else 12.dp, vertical = 4.dp)) {
        Column(
            Modifier.fillMaxWidth().clip(shape).background(palette.surfaceBg)
                .border(1.dp, palette.controlBorder, shape).padding(horizontal = 4.dp, vertical = if (compact) 0.dp else 3.dp),
        ) {
            if (!compact && attachments.isNotEmpty()) AttachmentChips(attachments, onRemove.takeUnless { sending })
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                attachmentAction()
                BasicTextField(
                    value = draft,
                    onValueChange = onDraft,
                    enabled = editable,
                    textStyle = MaterialTheme.typography.bodyLarge.copy(color = palette.textPrimary),
                    minLines = 1,
                    maxLines = height.draftLines,
                    cursorBrush = SolidColor(palette.accent),
                    modifier = Modifier.weight(1f).heightIn(min = 48.dp, max = height.draftMaxHeight),
                    decorationBox = { inputField ->
                        Box(Modifier.fillMaxWidth().padding(start = if (onAttach == null) 10.dp else 2.dp,
                            end = 4.dp, top = 8.dp, bottom = 8.dp), contentAlignment = Alignment.CenterStart) {
                            if (draft.isEmpty()) Text(placeholder, style = MaterialTheme.typography.bodyMedium,
                                color = palette.textSecondary, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            inputField()
                        }
                    },
                )
                if (onStop != null) TouchIconButton(onClick = onStop, enabled = stopEnabled) {
                    Box(Modifier.padding(start = 4.dp).size(36.dp).background(palette.errorSoft, CircleShape)
                        .semantics { contentDescription = "停止会话" }, contentAlignment = Alignment.Center) {
                        Box(Modifier.size(14.dp).background(if (stopEnabled) palette.statusErr else palette.textMuted, RoundedCornerShape(3.dp)))
                    }
                }
                TouchIconButton(enabled = canSend, onClick = { onSend?.invoke() }) {
                    Box(Modifier.padding(end = if (onStop != null) 4.dp else 0.dp).size(36.dp)
                        .background(if (canSend) palette.accent else palette.insetBg, CircleShape),
                        contentAlignment = Alignment.Center) {
                        if (sending) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                        else PluginIcon("arrow-up", if (canSend) palette.accentFg else palette.textMuted,
                            Modifier.size(20.dp), if (onStop == null) "发送" else "发送插话")
                    }
                }
            }
        }
        if (height.showExtras && !metadata.isNullOrBlank()) {
            Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp).padding(top = 4.dp, bottom = 2.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                if (!hostName.isNullOrBlank()) Text(shortHostName(hostName), Modifier.weight(1f, fill = false),
                    style = MaterialTheme.typography.labelSmall, color = palette.textSecondary,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(metadata, Modifier.horizontalScroll(rememberScrollState()), maxLines = 1,
                    style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ApprovalCard(
    approval: PendingApproval,
    enabled: Boolean,
    onDecision: (ApprovalChoice) -> Unit,
) {
    val palette = LocalTetherPalette.current
    var expanded by rememberSaveable(approval.requestId, approval.approvalId) { mutableStateOf(true) }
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
        FlowRow(
            Modifier.fillMaxWidth().padding(vertical = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            for (choice in approvalChoices(approval)) {
                val select = { onDecision(choice) }
                val bounds = Modifier.heightIn(min = 48.dp)
                when {
                    !choice.allow -> TextButton(onClick = select, enabled = enabled, modifier = bounds) {
                        Text(choice.label, color = if (enabled) palette.errorText else palette.textMuted)
                    }
                    choice.optionId == "accept" || choice.optionId == "turn" ->
                        Button(onClick = select, enabled = enabled, modifier = bounds) { Text(choice.label) }
                    else -> OutlinedButton(onClick = select, enabled = enabled, modifier = bounds) { Text(choice.label) }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun QuestionCard(
    request: PendingUserQuestion,
    progress: QuestionProgress,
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
            horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            TextButton(onClick = { onAnswer(null) }, enabled = enabled) { Text("跳过") }
            if (!firstPage) TextButton(onClick = { progress.page-- }, enabled = enabled) { Text("上一题") }
            if (question != null) {
                Button(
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
        Modifier.fillMaxWidth().clip(shape).background(palette.warnSoft)
            .border(1.dp, palette.statusWarn.copy(alpha = 0.34f), shape).padding(horizontal = 10.dp, vertical = 2.dp),
    ) { content() }
}

@Composable
internal fun AttachmentChips(attachments: List<Uri>, onRemove: ((Uri) -> Unit)?) {
    if (attachments.isEmpty()) return
    Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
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
