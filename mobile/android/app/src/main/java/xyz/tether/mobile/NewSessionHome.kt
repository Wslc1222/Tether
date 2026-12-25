package xyz.tether.mobile

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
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
    if (sheet != null) ModalBottomSheet(onDismissRequest = { sheet = null }) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp)) {
            @Composable fun option(label: String, selected: Boolean, choose: () -> Unit) {
                TextButton(onClick = choose, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
                    Text(if (selected) "✓  $label" else label)
                }
            }
            when (sheet) {
                0 -> state.workspaces.forEach { w ->
                    option("${w.name} · ${shortWorkspacePath(w.path)}", w == workspace) {
                        workspaceId = w.id
                        runnerId = null
                        onWorkspaceSelected(w.id)
                        sheet = null
                    }
                }
                1 -> {
                    Text("执行器")
                    runners.forEach { option(it.displayName, it == runner) { runnerId = it.id } }
                    Text("模型")
                    models.forEach { option(it, it == model) { modelOverride = it; sheet = null } }
                }
                2 -> levels.forEach { option(thinkingLabel(it), it == thinking) { thinkingOverride = it; sheet = null } }
                else -> {
                    option("跟随主机默认 · ${state.permissionMode.displayLabel}", permissionOverride == null) {
                        permissionOverride = null
                        sheet = null
                    }
                    PermissionMode.entries.forEach {
                        option(it.displayLabel, it == permissionOverride) { permissionOverride = it; sheet = null }
                    }
                }
            }
        }
    }

    ConversationViewport(Modifier.fillMaxSize(), content = { height ->
        ConversationHeader("新对话", onMenu, state.pendingCount, compactHeight = height.compact)
        Column(
            Modifier.weight(1f).widthIn(max = maxWidth).fillMaxWidth()
                .verticalScroll(rememberScrollState()).padding(horizontal = if (compact) 14.dp else 20.dp).padding(top = if (compact) 10.dp else 18.dp, bottom = 12.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            OtherPendingBanner(state, null, onPending, onQuick)
            ConnectionBanner(connection, onRetry)
            Spacer(Modifier.height(if (height.compact) 8.dp else 72.dp))
            Text("今天想让 Mac 做什么？", style = MaterialTheme.typography.headlineSmall)
            if (!configured) Text(if (workspace == null) "请在主机添加工作区" else "等待可用执行器与主机连接")
            Spacer(Modifier.height(20.dp))
            commonCommands.forEach { command ->
                TetherCard(Modifier.padding(vertical = 5.dp).clickable(!sending) { ui.draft = command }) {
                    Text(command, color = palette.textSecondary)
                }
            }

        }
    }, composer = { height ->
        Column(Modifier.widthIn(max = maxWidth).fillMaxWidth()) {
            ui.failure?.let {
                Text(it, Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 6.dp),
                    style = MaterialTheme.typography.bodySmall, color = palette.errorText)
            }
            Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 10.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                listOf(workspace?.name ?: "工作区", "${runner?.displayName ?: "执行器"} · ${model ?: "默认模型"}",
                    thinking?.let(::thinkingLabel) ?: "默认思考", permissionOverride?.displayLabel ?: "跟随主机默认"
                ).forEachIndexed { index, name ->
                    TextButton(onClick = { sheet = index }, enabled = canConfigure && (index != 2 || levels.isNotEmpty()),
                        colors = ButtonDefaults.textButtonColors(containerColor = palette.insetBg)) { Text(name) }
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
