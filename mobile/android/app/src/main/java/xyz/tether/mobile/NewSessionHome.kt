package xyz.tether.mobile

import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun NewSessionHome(
    endpoint: SessionEndpoint,
    initialWorkspaceId: String?,
    onWorkspaceSelected: (String) -> Unit,
    onMenu: () -> Unit,
    onPending: (String) -> Unit,
    onCreated: (String) -> Unit,
    onRetry: (() -> Unit)?,
) {
    val connection by endpoint.state.collectAsState()
    val state = connection.sessionState
    val hostKey = connection.hostKey
    val connected = connection.phase == ConnectionPhase.CONNECTED
    val palette = TetherPalette
    val scope = rememberCoroutineScope()
    var workspaceId by rememberSaveable(initialWorkspaceId) { mutableStateOf(initialWorkspaceId) }
    val workspace = state.workspaces.firstOrNull { it.id == workspaceId } ?: state.workspaces.firstOrNull()
    val runners = state.runners.filter(RunnerInfo::available)
    var runnerId by rememberSaveable { mutableStateOf<String?>(null) }
    val runner = runners.firstOrNull { it.id == runnerId }
        ?: runners.firstOrNull { it.id == workspace?.defaultRunner }
        ?: runners.firstOrNull()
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
    val configured = connected && workspace != null && runner != null
    val canConfigure = connected && !sending && preparedSessionId == null
    val shape = RoundedCornerShape(15.dp)

    Column(Modifier.fillMaxSize().imePadding(), horizontalAlignment = Alignment.CenterHorizontally) {
        ConversationHeader("新建远程会话", onMenu, state.pendingCount) {
            Row(
                Modifier.padding(end = 10.dp).clip(CircleShape).background(palette.surfaceBg)
                    .border(1.dp, palette.hairline, CircleShape).padding(horizontal = 10.dp, vertical = 7.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically,
            ) {
                StatusDot(if (connected) palette.statusOk else palette.textSecondary)
                Text(
                    connection.hostInfo?.hostName ?: "主机",
                    Modifier.widthIn(max = 104.dp), style = MaterialTheme.typography.labelSmall,
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
        }
        OtherPendingBanner(state, null, onPending)
        ConnectionBanner(connection, onRetry)
        Column(
            Modifier.weight(1f).widthIn(max = 520.dp).fillMaxWidth()
                .verticalScroll(rememberScrollState()).padding(horizontal = 20.dp).padding(top = 42.dp, bottom = 16.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            val emblem = RoundedCornerShape(17.dp)
            Box(
                Modifier.size(50.dp).clip(emblem).background(palette.accentSoft).border(1.dp, palette.accent, emblem),
                contentAlignment = Alignment.Center,
            ) {
                Text("T", style = MaterialTheme.typography.headlineSmall, color = palette.accent, fontWeight = FontWeight.Bold)
            }
            Text(
                "要让 Mac 上的 Agent 做什么？",
                Modifier.padding(top = 12.dp), style = MaterialTheme.typography.titleLarge, textAlign = TextAlign.Center,
            )
            if (configured) Text(
                "已预设工作区与执行器，可以直接发送指令",
                Modifier.padding(top = 3.dp), style = MaterialTheme.typography.bodySmall,
                textAlign = TextAlign.Center, color = palette.textSecondary,
            )
            Column(
                Modifier.fillMaxWidth().padding(top = 22.dp).clip(shape).background(palette.surfaceBg)
                    .border(1.dp, palette.hairline, shape).padding(horizontal = 12.dp, vertical = 5.dp),
            ) {
                NewSessionParameter("工作区") {
                    ParameterChoice(
                        text = workspace?.name ?: if (connected) "Mac 上暂无工作区" else "等待连接",
                        detail = workspace?.path,
                        options = state.workspaces,
                        enabled = canConfigure,
                        label = Workspace::name,
                        optionDetail = Workspace::path,
                        onSelect = { workspaceId = it.id; onWorkspaceSelected(it.id); runnerId = null },
                    )
                }
                HorizontalDivider(color = palette.hairline)
                NewSessionParameter("执行器") {
                    if (runners.size == 2) {
                        Row(Modifier.fillMaxWidth().selectableGroup(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            runners.forEach { option ->
                                val active = option.id == runner?.id
                                val optionShape = RoundedCornerShape(10.dp)
                                Row(
                                    Modifier.weight(1f).clip(optionShape)
                                        .background(if (active) palette.accentSoft else palette.insetBg)
                                        .border(1.dp, if (active) palette.accent else palette.hairline, optionShape)
                                        .selectable(active, enabled = canConfigure, role = Role.RadioButton) {
                                            runnerId = option.id
                                        }.heightIn(min = 36.dp).padding(horizontal = 7.dp),
                                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp),
                                ) {
                                    StatusDot(RunnerColor(option.id))
                                    Text(option.displayName, style = MaterialTheme.typography.labelSmall,
                                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                                }
                            }
                        }
                    } else ParameterChoice(
                        text = runner?.displayName ?: "暂无可用执行器", options = runners, enabled = canConfigure,
                        label = RunnerInfo::displayName, onSelect = { runnerId = it.id },
                    )
                }
                HorizontalDivider(color = palette.hairline)
                NewSessionParameter("模型 / 思考") {
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        ParameterChoice(
                            text = model ?: "默认模型", options = models, enabled = canConfigure, label = { it },
                            onSelect = { modelOverride = it }, modifier = Modifier.weight(1.35f),
                        )
                        ParameterChoice(
                            text = thinking?.let { "思考 ${thinkingLabel(it)}" } ?: "思考 默认",
                            options = levels, enabled = canConfigure, label = ::thinkingLabel,
                            onSelect = { thinkingOverride = it }, modifier = Modifier.weight(1f),
                        )
                    }
                }
                HorizontalDivider(color = palette.hairline)
                NewSessionParameter("执行权限") {
                    FlowRow(Modifier.selectableGroup(), horizontalArrangement = Arrangement.spacedBy(5.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        PermissionMode.entries.forEach { mode ->
                            val selected = permissionMode == mode
                            Text(
                                when (mode) {
                                    PermissionMode.CliDefault -> "跟随 CLI"
                                    PermissionMode.ReadOnly -> "只读"
                                    PermissionMode.AutoExecute -> "自动执行"
                                    PermissionMode.FullAccess -> "完全访问"
                                },
                                Modifier.clip(CircleShape).background(if (selected) palette.accentSoft else palette.insetBg)
                                    .border(1.dp, if (selected) palette.accent else palette.hairline, CircleShape)
                                    .selectable(selected, enabled = connected && !sending, role = Role.RadioButton) {
                                        permissionOverride = mode
                                    }.padding(horizontal = 8.dp, vertical = 6.dp),
                                style = MaterialTheme.typography.labelSmall,
                                color = if (selected) palette.accent else palette.textSecondary, maxLines = 1,
                            )
                        }
                    }
                }
                if (permissionOverride != null && permissionMode != state.permissionMode) {
                    Text("发送时更新此 Mac 的默认权限", Modifier.padding(bottom = 5.dp),
                        style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
                }
            }
            Column(Modifier.fillMaxWidth().padding(top = 16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text("常用远程指令", style = MaterialTheme.typography.labelMedium, color = palette.textSecondary)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    listOf("检查当前分支 git status 与最近报错", "跑一遍单元测试并汇总失败项").forEach { command ->
                        Text(command, Modifier.clip(CircleShape).background(palette.railBg).border(1.dp, palette.hairline, CircleShape)
                            .clickable(enabled = !sending, role = Role.Button) {
                                prompt = if (prompt.isBlank()) command else "${prompt.trimEnd()}\n$command"
                            }.padding(horizontal = 12.dp, vertical = 7.dp),
                            style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
                    }
                }
            }
        }

        failure?.let {
            Text(it, Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 6.dp),
                style = MaterialTheme.typography.bodySmall, color = palette.statusErr)
        }
        ConversationComposer(
            draft = prompt,
            onDraft = { prompt = it },
            placeholder = if (configured) "给 ${workspace.name} 里的 ${runner.displayName} 发一条指令…" else "输入首轮指令…",
            enabled = configured,
            sending = sending,
            attachments = attachments.takeIf { runner?.supportsImages == true }.orEmpty(),
            onRemove = { uri -> attachments = attachments - uri; uploaded.remove(uri) },
            onAttach = if (runner?.supportsImages == true) {
                { picker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) }
            } else null,
            onSend = send@{
                if (sending || workspace == null || runner == null) return@send
                val text = prompt.trim()
                val images = attachments.takeIf { runner.supportsImages }.orEmpty()
                if (text.isBlank() && images.isEmpty()) return@send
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
                            if (permissionOverride != null && endpoint.state.value.sessionState.permissionMode != permissionMode) {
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
        )
    }
}

@Composable
private fun NewSessionParameter(label: String, content: @Composable () -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 46.dp).padding(vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(5.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, Modifier.width(67.dp), style = MaterialTheme.typography.labelSmall, color = TetherPalette.textSecondary)
        Box(Modifier.weight(1f)) { content() }
    }
}

@Composable
private fun <T> ParameterChoice(
    text: String,
    options: List<T>,
    enabled: Boolean,
    label: (T) -> String,
    onSelect: (T) -> Unit,
    modifier: Modifier = Modifier,
    detail: String? = null,
    optionDetail: ((T) -> String)? = null,
) {
    val palette = TetherPalette
    var expanded by remember { mutableStateOf(false) }
    val shape = RoundedCornerShape(10.dp)
    Box(modifier) {
        Row(
            Modifier.fillMaxWidth().clip(shape).background(palette.insetBg).border(1.dp, palette.controlBorder, shape)
                .clickable(enabled && options.isNotEmpty(), role = Role.Button) { expanded = true }
                .heightIn(min = 34.dp).padding(horizontal = 7.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            Text(text, Modifier.weight(1f, fill = detail == null), style = MaterialTheme.typography.labelMedium,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (detail != null) Text(detail, Modifier.weight(1.25f), style = MaterialTheme.typography.labelSmall,
                color = palette.textSecondary, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (options.isNotEmpty()) Icon(Icons.Filled.KeyboardArrowDown, null, Modifier.size(15.dp), palette.textSecondary)
        }
        DropdownMenu(expanded, { expanded = false }) {
            for (option in options) DropdownMenuItem(
                text = {
                    Column {
                        Text(label(option))
                        optionDetail?.let { Text(it(option), style = MaterialTheme.typography.labelSmall, color = palette.textSecondary) }
                    }
                },
                onClick = { expanded = false; onSelect(option) },
            )
        }
    }
}
