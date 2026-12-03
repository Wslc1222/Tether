package xyz.tether.mobile

import android.content.ClipData
import android.content.ClipboardManager
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.InputChip
import androidx.compose.material3.LinearProgressIndicator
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
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import kotlin.math.roundToInt

internal const val PHOTO_LIMIT = 5

@Composable
fun SessionDetail(
    sessionId: String,
    endpoint: SessionEndpoint,
    onBack: () -> Unit,
    onError: (String) -> Unit,
) {
    val connection by endpoint.state.collectAsState()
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
    var loadingTimeline by remember(sessionId) { mutableStateOf(false) }
    var timelineError by remember(sessionId) { mutableStateOf<String?>(null) }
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
                listState.scrollToItem(0)
            }
        } finally {
            loadingTimeline = false
        }
    }

    LaunchedEffect(sessionId, connected) {
        if (connected && state.timeline?.sessionId != sessionId) loadTimeline(older = false)
    }
    DisposableEffect(sessionId, endpoint) {
        onDispose { endpoint.closeTimeline(sessionId) }
    }

    Column(Modifier.fillMaxSize().imePadding()) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 66.dp).padding(end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = onBack) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "返回")
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    session?.title?.ifBlank { "未命名会话" } ?: "会话",
                    style = MaterialTheme.typography.titleMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (session != null) {
                    val source = when (val brainId = session.origin.brainId) {
                        null -> "本地"
                        "dot" -> "Dot"
                        "grok" -> "Grok Bot"
                        else -> brainId
                    }
                    val meta = listOfNotNull(
                        "$source → ${runner?.displayName ?: session.runnerId}",
                        session.model,
                        session.thinkingLevel?.let(::thinkingLabel),
                    )
                    Text(
                        meta.joinToString(" · "),
                        style = MaterialTheme.typography.labelSmall,
                        color = palette.textSecondary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            if (running) StatusPill("运行中", palette.statusOk, Modifier.padding(start = 8.dp))
            Box {
                IconButton(onClick = { menuOpen = true }) {
                    Icon(Icons.Filled.MoreVert, contentDescription = "更多")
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
        HorizontalDivider(color = palette.hairline)
        (state.usages[sessionId] ?: session?.usage)?.let { UsageBar(it) }

        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
            val controlMaxHeight = maxHeight * 0.58f
            Column(Modifier.fillMaxSize()) {
                SessionTimeline(
                    window = state.timeline?.takeIf { it.sessionId == sessionId },
                    listState = listState,
                    runnerId = session?.runnerId.orEmpty(),
                    loading = loadingTimeline,
                    connected = connected,
                    error = timelineError,
                    onOlder = { scope.launch { loadTimeline(older = true) } },
                    onLatest = { scope.launch { loadTimeline(older = false) } },
                    modifier = Modifier.weight(1f),
                )
                val approval = state.approvals[sessionId]
                val question = state.questions[sessionId]
                if (approval != null || question != null) {
                    Column(
                        Modifier.fillMaxWidth().heightIn(max = controlMaxHeight)
                            .verticalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 8.dp),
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
        HorizontalDivider(color = palette.hairline)
        Column(
            Modifier.fillMaxWidth().background(palette.surfaceBg).padding(horizontal = 12.dp, vertical = 7.dp),
        ) {
            AttachmentChips(attachments) { uri ->
                attachments = attachments - uri
                uploaded.remove(uri)
            }
            Row(verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                if (runner?.supportsImages == true) {
                    IconButton(
                        enabled = canEdit && !acting && attachments.size < PHOTO_LIMIT,
                        onClick = { picker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) },
                    ) { ScreenshotIcon("添加截图") }
                }
                OutlinedTextField(
                    value = draft,
                    onValueChange = { draft = it },
                    enabled = canEdit && !acting,
                    modifier = Modifier.weight(1f),
                    placeholder = {
                        Text(
                            when {
                                !connected -> "主机连接已断开"
                                running && !canEdit -> "执行器暂不支持运行中插话"
                                running -> "追加指令"
                                else -> "输入指令"
                            },
                            style = MaterialTheme.typography.bodyMedium,
                        )
                    },
                    textStyle = MaterialTheme.typography.bodyMedium,
                    minLines = 1,
                    maxLines = 4,
                    shape = RoundedCornerShape(12.dp),
                )
                if (running) {
                    IconButton(enabled = connected && !stopping, onClick = ::stop) {
                        Canvas(
                            Modifier.size(19.dp).semantics { contentDescription = "停止会话" },
                        ) {
                            val radius = 3.dp.toPx()
                            drawRoundRect(palette.statusErr, cornerRadius = CornerRadius(radius))
                        }
                    }
                }
                val canSend = canEdit && !acting && (draft.isNotBlank() || attachments.isNotEmpty())
                if (!running || runner?.supportsSteer == true) {
                    FilledIconButton(
                        enabled = canSend,
                        onClick = {
                            val prompt = draft.trim()
                            val images = attachments
                            val hostKey = connection.hostKey
                            act {
                                val remoteImages = images.map { uri ->
                                    uploaded[uri] ?: endpoint.uploadImage(uri, expectedHostKey = hostKey)
                                        .also { uploaded[uri] = it }
                                }
                                if (running) {
                                    endpoint.submitFollowUp(sessionId, prompt, remoteImages, expectedHostKey = hostKey)
                                } else {
                                    endpoint.sendPrompt(sessionId, prompt, remoteImages, expectedHostKey = hostKey)
                                }
                                draft = ""
                                attachments = emptyList()
                                uploaded.clear()
                            }
                        },
                        shape = RoundedCornerShape(12.dp),
                    ) {
                        Icon(
                            Icons.AutoMirrored.Filled.Send,
                            contentDescription = if (running) "发送插话" else "发送",
                        )
                    }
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
                        val hostKey = connection.hostKey
                        act {
                            endpoint.deleteSession(sessionId, expectedHostKey = hostKey)
                            onBack()
                        }
                    },
                ) { Text("删除", color = palette.statusErr) }
            },
            dismissButton = { TextButton(onClick = { confirmingDeletion = false }) { Text("取消") } },
        )
    }
}

@Composable
private fun UsageBar(usage: SessionUsage) {
    val palette = LocalTetherPalette.current
    val context = usage.context
    val window = context?.windowTokens?.takeIf { it > 0L }
    val tokens = usage.lastTurn ?: usage.sessionTotal
    val input = tokens?.inputTokens?.takeIf { it > 0L }
    val cached = tokens?.cachedInputTokens
    if (context == null && (input == null || cached == null)) return
    Column(
        Modifier.fillMaxWidth().background(palette.railBg).padding(horizontal = 16.dp, vertical = 7.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            if (context != null) {
                val used = "%,d".format(context.usedTokens)
                val capacity = window?.let { " / " + "%,d".format(it) }.orEmpty()
                Text("上下文 $used$capacity", style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
            }
            if (input != null && cached != null) {
                val percent = (100.0 * cached / input).coerceIn(0.0, 100.0).roundToInt()
                Text("缓存命中 $percent%", style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
            }
        }
        if (context != null && window != null) {
            LinearProgressIndicator(
                progress = { (context.usedTokens.toDouble() / window).coerceIn(0.0, 1.0).toFloat() },
                modifier = Modifier.fillMaxWidth().height(2.dp),
                color = palette.accent,
                trackColor = palette.controlBorder,
            )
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
    TetherCard(Modifier.fillMaxWidth()) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(Icons.Filled.Lock, contentDescription = null, tint = palette.statusWarn, modifier = Modifier.size(19.dp))
            Text(approval.title, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
            StatusPill("待确认", palette.statusWarn)
        }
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
    TetherCard(Modifier.fillMaxWidth()) {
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
        }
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
