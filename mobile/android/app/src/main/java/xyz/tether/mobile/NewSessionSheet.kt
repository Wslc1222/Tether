package xyz.tether.mobile

import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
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
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun NewSessionSheet(
    endpoint: SessionEndpoint,
    onDismiss: () -> Unit,
    onCreated: (String) -> Unit,
    onError: (String) -> Unit,
) {
    val connection by endpoint.state.collectAsState()
    val state = connection.sessionState
    val hostKey = remember { connection.hostKey }
    val connected = connection.phase == ConnectionPhase.CONNECTED && hostKey == connection.hostKey
    val palette = LocalTetherPalette.current
    val scope = rememberCoroutineScope()
    val host = connection.hostInfo?.hostName ?: "主机"
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var workspaceId by rememberSaveable { mutableStateOf<String?>(null) }
    val workspace = state.workspaces.firstOrNull { it.id == workspaceId } ?: state.workspaces.firstOrNull()
    val runnerIds = listOf("codex", "agy")
    val runners = state.runners.filter { it.id in runnerIds }
    var runnerId by rememberSaveable { mutableStateOf<String?>(null) }
    val runner = runners.firstOrNull { it.id == runnerId }
        ?: runners.firstOrNull { it.available && it.id == workspace?.defaultRunner }
        ?: runners.firstOrNull { it.available }
    var modelOverride by rememberSaveable(runner?.id) { mutableStateOf<String?>(null) }
    val models = runner?.let { (it.detectedModels + listOfNotNull(it.defaultModel)).distinct() }.orEmpty()
    val model = modelOverride?.takeIf { it in models } ?: runner?.defaultModel ?: models.firstOrNull()
    val levels = runner?.thinkingLevelsFor(model).orEmpty()
    var thinkingOverride by rememberSaveable(runner?.id, model) { mutableStateOf<String?>(null) }
    val thinking = thinkingOverride?.takeIf { it in levels }
        ?: runner?.defaultThinkingLevel?.takeIf { it in levels }
        ?: levels.firstOrNull()
    var permissionOverride by rememberSaveable { mutableStateOf<PermissionMode?>(null) }
    val permissionMode = permissionOverride ?: state.permissionMode
    var prompt by rememberSaveable { mutableStateOf("") }
    var attachments by remember { mutableStateOf(emptyList<Uri>()) }
    var preparedSessionId by rememberSaveable { mutableStateOf<String?>(null) }
    val uploaded = remember { mutableStateMapOf<Uri, ImageAttachment>() }
    val picker = rememberLauncherForActivityResult(
        ActivityResultContracts.PickMultipleVisualMedia(PHOTO_LIMIT),
    ) { uris -> attachments = (attachments + uris).distinct().take(PHOTO_LIMIT) }
    var sending by remember { mutableStateOf(false) }
    var failure by remember { mutableStateOf<String?>(null) }
    val canConfigure = connected && !sending && preparedSessionId == null

    ModalBottomSheet(
        onDismissRequest = { if (!sending) onDismiss() },
        sheetState = sheet,
        containerColor = palette.surfaceBg,
        contentColor = palette.textPrimary,
        scrimColor = palette.canvasBg.copy(alpha = 0.68f),
        shape = RoundedCornerShape(topStart = 22.dp, topEnd = 22.dp),
    ) {
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 18.dp)
                .padding(bottom = 14.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text("新建远程会话", style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
                IconButton(onClick = onDismiss, enabled = !sending) {
                    Icon(Icons.Filled.Close, contentDescription = "关闭")
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(5.dp)) {
                FieldLabel("工作区")
                SheetChoice(
                    enabled = canConfigure && state.workspaces.isNotEmpty(),
                    options = state.workspaces,
                    label = { it.name },
                    detail = { it.path },
                    onSelect = { workspaceId = it.id },
                ) {
                    Text(
                        workspace?.name ?: "Mac 上暂无工作区",
                        color = if (workspace == null) palette.textSecondary else palette.textPrimary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    if (workspace != null) {
                        Text(
                            workspace.path,
                            modifier = Modifier.weight(1f),
                            color = palette.textSecondary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(5.dp)) {
                FieldLabel("执行器")
                Row(
                    Modifier.fillMaxWidth().selectableGroup(),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    runnerIds.forEach { id ->
                        val option = runners.firstOrNull { it.id == id }
                        val selected = runner?.id == id
                        val enabled = canConfigure && option?.available == true
                        val tint = RunnerColor(id)
                        Surface(
                            modifier = Modifier.weight(1f),
                            color = if (selected) palette.accent.copy(alpha = 0.09f) else palette.surfaceBg,
                            shape = RoundedCornerShape(10.dp),
                            border = BorderStroke(1.dp, if (selected) palette.accent else palette.controlBorder),
                        ) {
                            Column(
                                Modifier.selectable(selected, enabled = enabled, role = Role.RadioButton, onClick = {
                                    runnerId = id
                                }).heightIn(min = 60.dp).padding(horizontal = 10.dp, vertical = 8.dp),
                                verticalArrangement = Arrangement.spacedBy(3.dp),
                            ) {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                ) {
                                    Canvas(Modifier.size(7.dp)) {
                                        drawCircle(if (option?.available == true) tint else palette.textSecondary)
                                    }
                                    Text(
                                        if (id == "codex") "Codex" else "Antigravity",
                                        style = MaterialTheme.typography.labelLarge,
                                        modifier = Modifier.weight(1f),
                                    )
                                    if (selected) {
                                        Icon(Icons.Filled.Check, contentDescription = null, tint = palette.accent, modifier = Modifier.size(16.dp))
                                    }
                                }
                                Text(
                                    "$id · ${if (option?.available == true) "就绪" else "不可用"}",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = palette.textSecondary,
                                )
                            }
                        }
                    }
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(5.dp)) {
                FieldLabel("模型与思考程度")
                SheetChoice(
                    enabled = canConfigure && models.isNotEmpty(),
                    options = models,
                    label = { it },
                    onSelect = { modelOverride = it },
                ) {
                    Text(
                        model ?: "跟随执行器默认模型",
                        modifier = Modifier.weight(1f),
                        style = MaterialTheme.typography.bodyMedium,
                        color = if (model == null) palette.textSecondary else palette.textPrimary,
                    )
                }
                val standard = listOf("low", "medium", "high", "xhigh")
                val displayLevels = (standard + levels).distinct()
                if (displayLevels.size > standard.size) {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        displayLevels.forEach { level ->
                            val selectLevel = { thinkingOverride = level }
                            if (thinking == level) {
                                Button(enabled = canConfigure, onClick = selectLevel) { Text(thinkingLabel(level)) }
                            } else {
                                OutlinedButton(enabled = canConfigure && level in levels, onClick = selectLevel) {
                                    Text(thinkingLabel(level))
                                }
                            }
                        }
                    }
                } else {
                    SheetSegments(
                        options = displayLevels,
                        selected = thinking,
                        enabled = { canConfigure && it in levels },
                        label = ::thinkingLabel,
                        onSelect = { thinkingOverride = it },
                    )
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(5.dp)) {
                FieldLabel("执行权限（主机默认）")
                SheetSegments(
                    options = PermissionMode.entries,
                    selected = permissionMode,
                    enabled = { connected && !sending },
                    label = {
                        when (it) {
                            PermissionMode.CliDefault -> "跟随 CLI"
                            PermissionMode.ReadOnly -> "只读"
                            PermissionMode.AutoExecute -> "自动执行"
                        }
                    },
                    onSelect = { permissionOverride = it },
                )
            }

            Column(verticalArrangement = Arrangement.spacedBy(5.dp)) {
                FieldLabel("首轮指令")
                OutlinedTextField(
                    value = prompt,
                    onValueChange = { prompt = it },
                    enabled = !sending,
                    minLines = 2,
                    maxLines = 5,
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(10.dp),
                    textStyle = MaterialTheme.typography.bodyMedium,
                    placeholder = { Text("输入指令", style = MaterialTheme.typography.bodyMedium) },
                )
                if (runner?.supportsImages == true) {
                    AttachmentChips(attachments, if (sending) null else { uri ->
                        attachments = attachments - uri
                        uploaded.remove(uri)
                    })
                    TextButton(
                        enabled = !sending && attachments.size < PHOTO_LIMIT,
                        onClick = { picker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) },
                    ) {
                        ScreenshotIcon("添加截图")
                        Text("添加截图", modifier = Modifier.padding(start = 6.dp))
                    }
                }
            }
            if (failure != null || !connected) {
                Text(
                    failure ?: "主机连接已断开",
                    color = palette.statusErr,
                    style = MaterialTheme.typography.bodySmall,
                )
            }
            Button(
                enabled = connected && workspace != null && runner?.available == true && !sending &&
                    (prompt.isNotBlank() || (runner.supportsImages && attachments.isNotEmpty())),
                onClick = {
                    if (sending || workspace == null || runner == null) return@Button
                    val text = prompt.trim()
                    val images = attachments.takeIf { runner.supportsImages }.orEmpty()
                    val title = text.lineSequence().firstOrNull { it.isNotBlank() }?.take(60) ?: "截图会话"
                    sending = true
                    failure = null
                    scope.launch {
                        try {
                            remoteAction({ failure = it }) {
                                val remoteImages = images.map { uri ->
                                    uploaded[uri] ?: endpoint.uploadImage(uri, expectedHostKey = hostKey)
                                        .also { uploaded[uri] = it }
                                }
                                val id = preparedSessionId ?: endpoint.createSession(
                                    workspace.id, runner.id, title, model, thinking, expectedHostKey = hostKey,
                                ).id.also { preparedSessionId = it }
                                if (permissionOverride != null && connection.sessionState.permissionMode != permissionMode) {
                                    endpoint.setPermissionMode(permissionMode, expectedHostKey = hostKey)
                                }
                                endpoint.sendPrompt(id, text, remoteImages, expectedHostKey = hostKey)
                                onCreated(id)
                            }
                        } finally {
                            sending = false
                        }
                    }
                },
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                shape = RoundedCornerShape(12.dp),
            ) {
                Icon(Icons.AutoMirrored.Filled.Send, contentDescription = null, modifier = Modifier.size(18.dp))
                Text(
                    if (sending) "正在发送…" else "发送至 $host 执行",
                    modifier = Modifier.padding(start = 8.dp),
                )
            }
        }
    }
}

@Composable
private fun FieldLabel(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.labelMedium,
        fontWeight = FontWeight.SemiBold,
        color = LocalTetherPalette.current.textSecondary,
    )
}

@Composable
private fun <T> SheetChoice(
    enabled: Boolean,
    options: List<T>,
    label: (T) -> String,
    detail: ((T) -> String)? = null,
    onSelect: (T) -> Unit,
    selection: @Composable androidx.compose.foundation.layout.RowScope.() -> Unit,
) {
    val palette = LocalTetherPalette.current
    var open by remember { mutableStateOf(false) }
    Box(Modifier.fillMaxWidth()) {
        OutlinedButton(
            enabled = enabled,
            onClick = { open = true },
            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
            contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 12.dp, vertical = 8.dp),
            border = BorderStroke(1.dp, palette.controlBorder),
            shape = RoundedCornerShape(10.dp),
        ) {
            Row(
                Modifier.weight(1f),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                content = selection,
            )
            Icon(Icons.Filled.KeyboardArrowDown, contentDescription = null, tint = palette.textSecondary)
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            options.forEach { option ->
                DropdownMenuItem(
                    text = {
                        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(label(option), style = MaterialTheme.typography.bodyMedium)
                            detail?.invoke(option)?.let {
                                Text(it, color = palette.textSecondary, style = MaterialTheme.typography.bodySmall)
                            }
                        }
                    },
                    onClick = { open = false; onSelect(option) },
                )
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun <T> SheetSegments(
    options: List<T>,
    selected: T?,
    enabled: (T) -> Boolean,
    label: (T) -> String,
    onSelect: (T) -> Unit,
) {
    val palette = LocalTetherPalette.current
    SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
        options.forEachIndexed { index, option ->
            SegmentedButton(
                selected = option == selected,
                enabled = enabled(option),
                onClick = { onSelect(option) },
                shape = SegmentedButtonDefaults.itemShape(index, options.size),
                icon = {},
                modifier = Modifier.heightIn(min = 48.dp),
                colors = SegmentedButtonDefaults.colors(
                    activeContainerColor = palette.accent.copy(alpha = 0.16f),
                    activeContentColor = palette.accent,
                    activeBorderColor = palette.accent,
                    inactiveContainerColor = palette.insetBg,
                    inactiveContentColor = palette.textPrimary,
                    inactiveBorderColor = palette.controlBorder,
                ),
            ) {
                Text(label(option), style = MaterialTheme.typography.labelMedium)
            }
        }
    }
}
