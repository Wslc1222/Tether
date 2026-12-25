package xyz.tether.mobile

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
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

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun NewSessionHome(
    ui: ConversationState,
    endpoint: SessionEndpoint,
    initialWorkspaceId: String?,
    onWorkspaceSelected: (String) -> Unit,
    onMenu: () -> Unit,
    onQuick: (String) -> Unit,
    pluginActions: @Composable (() -> Unit) -> Unit,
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
    var sheet by remember { mutableStateOf<Int?>(null) }
    val picker = rememberLauncherForActivityResult(
        ActivityResultContracts.PickMultipleVisualMedia(PHOTO_LIMIT),
    ) { uris -> ui.attachments = (ui.attachments + uris).distinct().take(PHOTO_LIMIT) }
    val sending = ui.acting
    LaunchedEffect(ui.createdSessionId) { ui.createdSessionId?.let(onCreated) }
    val configured = connected && workspace != null && runner != null
    val canConfigure = connected && !sending && ui.preparedSessionId == null
    val parameters = listOf("选择工作区", "执行器与模型", "思考深度", "会话权限")
    sheet?.let { index ->
        TetherSheet(parameters[index], { sheet = null }) {
            when (index) {
                0 -> state.workspaces.forEach { w ->
                    SheetOption(w.name, "folder", w == workspace, shortWorkspacePath(w.path)) {
                        workspaceId = w.id
                        runnerId = null
                        onWorkspaceSelected(w.id)
                        sheet = null
                    }
                }
                1 -> {
                    Text("执行器", style = MaterialTheme.typography.labelMedium, color = palette.textSecondary)
                    runners.forEach { item ->
                        SheetOption(item.displayName, "square-terminal", item == runner, item.defaultModel) {
                            runnerId = item.id
                        }
                    }
                    Text("模型", Modifier.padding(top = 8.dp), style = MaterialTheme.typography.labelMedium,
                        color = palette.textSecondary)
                    if (models.isEmpty()) SheetOption("执行器默认模型", "layers", true) { sheet = null }
                    models.forEach { item ->
                        SheetOption(item, "layers", item == model) { modelOverride = item; sheet = null }
                    }
                }
                2 -> levels.forEach { level ->
                    SheetOption(thinkingLabel(level), "sparkles", level == thinking) { thinkingOverride = level; sheet = null }
                }
                else -> {
                    SheetOption("跟随主机默认", "monitor", permissionOverride == null,
                        "当前为${state.permissionMode.displayLabel}") { permissionOverride = null; sheet = null }
                    PermissionMode.entries.forEach { mode ->
                        val detail = when (mode) {
                            PermissionMode.CliDefault -> "使用执行器原生权限设置"
                            PermissionMode.ReadOnly -> "仅允许读取，不修改文件"
                            PermissionMode.AutoExecute -> "按执行器的自动执行规则处理请求"
                            PermissionMode.FullAccess -> "允许完全访问，请谨慎使用"
                        }
                        SheetOption(mode.displayLabel, "shield", mode == permissionOverride, detail) {
                            permissionOverride = mode
                            sheet = null
                        }
                    }
                }
            }
        }
    }

    ConversationViewport(Modifier.fillMaxSize(), content = { height ->
        ConversationHeader("新会话", onMenu, state.pendingCount, compactHeight = height.compact,
            subtitle = listOfNotNull(workspace?.name, model ?: runner?.displayName).joinToString(" · "), online = connected)
        OtherPendingBanner(state, null, onPending, onQuick)
        ConnectionBanner(connection, onRetry)
        Column(
            Modifier.weight(1f).widthIn(max = 350.dp).fillMaxWidth().verticalScroll(rememberScrollState())
                .padding(horizontal = 22.dp, vertical = 12.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center,
        ) {
            Box(Modifier.size(if (height.compact) 48.dp else 64.dp)
                .background(palette.insetBg, RoundedCornerShape(20.dp)), contentAlignment = Alignment.Center) {
                PluginIcon("link", palette.button, Modifier.size(if (height.compact) 28.dp else 40.dp))
            }
            Text("从一句话开始", Modifier.padding(top = 16.dp), style = MaterialTheme.typography.headlineSmall)
            val host = connection.hostInfo?.hostName?.let(::shortHostName)
            Text(when {
                !connected -> "等待主机连接"
                workspace == null -> "请在主机添加工作区"
                runner == null -> "等待可用执行器"
                else -> listOfNotNull(workspace.name, host).joinToString("  ·  ")
            }, Modifier.padding(top = 8.dp), style = MaterialTheme.typography.bodyMedium,
                color = palette.textSecondary, textAlign = TextAlign.Center)
            Spacer(Modifier.height(if (height.compact) 12.dp else 28.dp))
            commonCommands.forEach { command ->
                TetherCard(Modifier.padding(vertical = 5.dp), radius = 16.dp, padding = PaddingValues(16.dp, 0.dp),
                    onClick = if (sending) null else ({ ui.draft = command })) {
                    Row(Modifier.heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        PluginIcon("zap", palette.button, Modifier.size(18.dp))
                        Text(command, Modifier.weight(1f), style = MaterialTheme.typography.labelLarge)
                        PluginIcon("arrow-right", palette.textSecondary, Modifier.size(15.dp))
                    }
                }
            }
        }
    }, composer = { height ->
        Column(Modifier.widthIn(max = maxWidth).fillMaxWidth()) {
            ui.failure?.let {
                Text(it, Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 6.dp),
                    style = MaterialTheme.typography.bodySmall, color = palette.errorText)
            }
            Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 13.dp, vertical = 6.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                listOf("folder" to (workspace?.name ?: "工作区"),
                    "square-terminal" to "${runner?.displayName ?: "执行器"} · ${model ?: "默认模型"}",
                    "sparkles" to (thinking?.let { "思考 · ${thinkingLabel(it)}" } ?: "默认思考"),
                    "shield" to (permissionOverride?.displayLabel ?: "跟随主机默认")
                ).forEachIndexed { index, (icon, label) ->
                    val available = canConfigure && (index != 2 || levels.isNotEmpty())
                    val tint = if (available) palette.textPrimary else palette.textMuted
                    Row(Modifier.clip(CircleShape).background(palette.insetBg)
                        .clickable(available, onClickLabel = parameters[index], role = Role.Button) { sheet = index }
                        .heightIn(min = 32.dp).padding(horizontal = 11.dp),
                        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                        PluginIcon(icon, tint, Modifier.size(13.dp))
                        Text(label, style = MaterialTheme.typography.labelSmall, color = tint, maxLines = 1)
                        if (available) PluginIcon("chevron-down", palette.textSecondary, Modifier.size(12.dp))
                    }
                }
            }
            ConversationComposer(
                pluginActions = pluginActions,
                height = height,
                draft = ui.draft,
                onDraft = { ui.draft = it },
                placeholder = if (runner != null) "给 ${runner.displayName} 发指令…" else "输入首轮指令…",
                enabled = configured,
                sending = sending,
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
                    val requested = permissionOverride
                    ui.act {
                        val remoteImages = ui.upload(endpoint, images)
                        val id = ui.preparedSessionId ?: endpoint.createSession(
                            workspace.id, runner.id, title, model, thinking, expectedHostKey = hostKey,
                            permissionMode = requested,
                        ).confirmPermission(requested).id.also { ui.preparedSessionId = it }
                        endpoint.sendPrompt(id, text, remoteImages, expectedHostKey = hostKey)
                        ui.clearDraft()
                        ui.createdSessionId = id
                    }
                },
            )
        }
    })
}

internal val commonCommands = listOf("检查当前分支与最近报错", "运行单元测试并汇总失败项", "总结当前工作区的未提交改动")
