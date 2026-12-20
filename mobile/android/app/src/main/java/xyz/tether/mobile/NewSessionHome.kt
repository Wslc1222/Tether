package xyz.tether.mobile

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
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.LaunchedEffect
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

internal fun shortWorkspacePath(path: String): String {
    val parts = path.split('/').filter(String::isNotEmpty)
    val home = path.startsWith("/Users/") && parts.size >= 2
    val directories = if (home) parts.drop(2) else parts
    val prefix = when {
        home && directories.isEmpty() -> return "~"
        home -> "~/"
        path.startsWith('/') -> "/"
        else -> ""
    }
    return prefix + (if (directories.size > 2) "…/" else "") + directories.takeLast(2).joinToString("/")
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun NewSessionHome(
    ui: ConversationState,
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
    val hostKey = ui.hostKey
    val connected = connection.phase == ConnectionPhase.CONNECTED
    val palette = TetherPalette
    val compact = LocalWindowClass.current == TetherWindowClass.Compact
    val maxWidth = if (compact) 600.dp else 640.dp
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
    val picker = rememberLauncherForActivityResult(
        ActivityResultContracts.PickMultipleVisualMedia(PHOTO_LIMIT),
    ) { uris -> ui.attachments = (ui.attachments + uris).distinct().take(PHOTO_LIMIT) }
    val sending = ui.acting
    LaunchedEffect(ui.createdSessionId) { ui.createdSessionId?.let(onCreated) }
    val configured = connected && workspace != null && runner != null
    val canConfigure = connected && !sending && ui.preparedSessionId == null
    val shape = RoundedCornerShape(15.dp)
    val commandShape = RoundedCornerShape(10.dp)

    ConversationViewport(Modifier.fillMaxSize().imePadding(), content = { height ->
        ConversationHeader("新建远程会话", onMenu, state.pendingCount, compactHeight = height.compact) {
            if (height.showExtras) Row(
                Modifier.padding(end = 6.dp).clip(CircleShape).background(palette.surfaceBg)
                    .border(1.dp, palette.hairline, CircleShape).padding(horizontal = 8.dp, vertical = 5.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically,
            ) {
                StatusDot(if (connected) palette.statusOk else palette.textSecondary)
                Text(
                    connection.hostInfo?.hostName?.let(::shortHostName) ?: "主机",
                    Modifier.widthIn(max = 148.dp), style = MaterialTheme.typography.labelSmall,
                )
            }
        }
        Column(
            Modifier.weight(1f).widthIn(max = maxWidth).fillMaxWidth()
                .verticalScroll(rememberScrollState()).padding(horizontal = if (compact) 14.dp else 20.dp).padding(top = if (compact) 10.dp else 18.dp, bottom = 12.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            if (height.showExtras) OtherPendingBanner(state, null, onPending)
            ConnectionBanner(connection, onRetry)
            val emblem = RoundedCornerShape(12.dp)
            Box(
                Modifier.size(if (compact) 34.dp else 44.dp).clip(emblem).background(palette.accent),
                contentAlignment = Alignment.Center,
            ) {
                Text("T", style = MaterialTheme.typography.titleLarge, color = palette.accentFg, fontWeight = FontWeight.Bold)
            }
            Text(
                "要让 Mac 上的 Agent 做什么？",
                Modifier.padding(top = 6.dp), style = if (compact) MaterialTheme.typography.titleMedium else MaterialTheme.typography.titleLarge, textAlign = TextAlign.Center,
            )
            if (configured) Text(
                "已预设工作区与执行器，可以直接发送指令",
                Modifier.padding(top = 3.dp), style = MaterialTheme.typography.bodySmall,
                textAlign = TextAlign.Center, color = palette.textSecondary,
            )
            Column(
                Modifier.fillMaxWidth().padding(top = 10.dp).clip(shape).background(palette.surfaceBg)
                    .border(1.dp, palette.hairline, shape).padding(horizontal = 12.dp, vertical = 5.dp),
            ) {
                NewSessionParameter("工作区") {
                    ParameterChoice(
                        text = workspace?.name ?: if (connected) "Mac 上暂无工作区" else "等待连接",
                        detail = workspace?.path?.let(::shortWorkspacePath),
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
                        Row(Modifier.fillMaxWidth().selectableGroup(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            runners.forEach { option ->
                                val active = option.id == runner?.id
                                val optionShape = RoundedCornerShape(10.dp)
                                Row(
                                    Modifier.weight(1f).selectable(active, enabled = canConfigure, role = Role.RadioButton) {
                                        runnerId = option.id
                                    }.padding(vertical = 5.dp).background(if (active) palette.accentSoft else palette.insetBg, optionShape)
                                        .border(1.dp, if (active) palette.accent else palette.hairline, optionShape)
                                        .heightIn(min = 38.dp).padding(horizontal = 6.dp),
                                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp),
                                ) {
                                    RunnerGlyph(option, Modifier.size(18.dp))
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
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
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
                NewSessionParameter("默认权限") {
                    Column(Modifier.selectableGroup()) {
                        for (pair in PermissionMode.entries.chunked(2)) {
                            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                for (mode in pair) TetherFilterChip(
                                    selected = permissionMode == mode,
                                    label = mode.displayLabel,
                                    onClick = { permissionOverride = mode },
                                    enabled = connected && !sending,
                                    modifier = Modifier.weight(1f),
                                    showCheck = false,
                                )
                            }
                        }
                    }
                }
                Text(
                    if (permissionOverride != null && permissionMode != state.permissionMode)
                        "发送时将更新此 Mac 全局默认权限，影响之后的新请求。"
                    else "此设置控制 Mac 全局默认权限，适用于之后的新请求。",
                    Modifier.padding(vertical = 4.dp), style = MaterialTheme.typography.bodySmall, color = palette.warnText,
                )
            }
            Column(Modifier.fillMaxWidth().padding(top = 12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text("常用远程指令", style = MaterialTheme.typography.labelMedium, color = palette.textSecondary)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    listOf("检查当前分支 git status 与最近报错", "跑一遍单元测试并汇总失败项").forEach { command ->
                        Text(command, Modifier
                            .clickable(enabled = !sending, role = Role.Button) {
                                ui.draft = if (ui.draft.isBlank()) command else "${ui.draft.trimEnd()}\n$command"
                            }.padding(vertical = 4.dp).background(palette.railBg, commandShape).border(1.dp, palette.hairline, commandShape)
                                .padding(horizontal = 10.dp, vertical = 9.dp),
                            style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
                    }
                }
            }
            ui.failure?.let {
                Text(it, Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 6.dp),
                    style = MaterialTheme.typography.bodySmall, color = palette.errorText)
            }
        }
    }, composer = { height ->
        Column(Modifier.widthIn(max = maxWidth).fillMaxWidth()) {
            ConversationComposer(
                height = height,
                draft = ui.draft,
                onDraft = { ui.draft = it },
                placeholder = if (runner != null) "给 ${runner.displayName} 发指令…" else "输入首轮指令…",
                enabled = configured,
                sending = sending,
                hostName = connection.hostInfo?.hostName,
                metadata = listOfNotNull(connection.rttMs?.let { "$it ms" }, "发送后创建会话").joinToString(" · "),
                attachments = ui.attachments.takeIf { runner?.supportsImages == true }.orEmpty(),
                onRemove = ui::removeAttachment,
                onAttach = if (runner?.supportsImages == true) {
                    { picker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) }
                } else null,
                onSend = send@{
                    if (sending || workspace == null || runner == null) return@send
                    val text = ui.draft.trim()
                    val images = ui.attachments.takeIf { runner.supportsImages }.orEmpty()
                    if (text.isBlank() && images.isEmpty()) return@send
                    val title = text.lineSequence().firstOrNull { it.isNotBlank() }?.take(60) ?: "截图会话"
                    val updatePermission = permissionOverride != null
                    ui.act {
                        val remoteImages = ui.upload(endpoint, images)
                        val id = ui.preparedSessionId ?: endpoint.createSession(
                            workspace.id, runner.id, title, model, thinking, expectedHostKey = hostKey,
                        ).id.also { ui.preparedSessionId = it }
                        if (updatePermission && endpoint.state.value.sessionState.permissionMode != permissionMode) {
                            endpoint.setPermissionMode(permissionMode, expectedHostKey = hostKey)
                        }
                        endpoint.sendPrompt(id, text, remoteImages, expectedHostKey = hostKey)
                        ui.clearDraft()
                        ui.createdSessionId = id
                    }
                },
            )
        }
    })
}

@Composable
private fun NewSessionParameter(label: String, content: @Composable () -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 52.dp).padding(vertical = 2.dp),
        horizontalArrangement = Arrangement.spacedBy(5.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, Modifier.width(60.dp), style = MaterialTheme.typography.labelSmall, color = TetherPalette.textSecondary)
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
            Modifier.fillMaxWidth().clickable(enabled && options.isNotEmpty(), role = Role.Button) { expanded = true }
                .padding(vertical = 5.dp).background(palette.insetBg, shape).border(1.dp, palette.controlBorder, shape)
                .heightIn(min = 38.dp).padding(horizontal = 7.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            Text(text, Modifier.weight(1f), style = MaterialTheme.typography.labelMedium,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (detail != null) Text(detail, Modifier.weight(2f), style = MaterialTheme.typography.labelSmall,
                color = palette.textSecondary, maxLines = 1, overflow = TextOverflow.StartEllipsis)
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
