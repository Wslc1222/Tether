@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
package xyz.tether.mobile

import android.graphics.Bitmap
import android.util.LruCache
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.*
import kotlinx.serialization.json.*

// 标签处于后台时保留入口和元数据，只有聚焦的槽位进入挂载列表。
internal class PluginWindows {
    var sheets by mutableStateOf(listOf<PluginSlot>())
    var params by mutableStateOf(emptyMap<PluginSlot,JsonObject>())
        private set

    fun update(slot: PluginSlot, data: JsonObject) {
        if (!data.flag("open",true)) return close(slot)
        val previous = params[slot]
        val next = if (slot.slot == "command_tab" && previous != null) JsonObject(previous + data) else data
        params = params + (slot to next)
        if (data.flag("focus",true)) show(slot)
    }

    fun close(slot: PluginSlot) {
        params = params - slot
        sheets = sheets - slot
    }

    fun show(slot: PluginSlot) {
        if (slot.slot == "command_tab" && slot !in params)
            params = params + (slot to JsonObject(emptyMap()))
        sheets = when (slot.slot) {
            "modal" -> sheets.filterNot { it.slot == "modal" } + slot
            "command_tab" -> listOf(slot)
            else -> sheets.filter { it.slot == "command_tab" } + slot
        }
    }
}

internal class MobilePlugins(
    val endpoint: RelayMacEndpoint,
    val host: String?,
    val scope: CoroutineScope,
    val error: (String) -> Unit,
) {
    var active by mutableStateOf<String?>(null)
    val windows = PluginWindows()
    val dialogs = PluginDialogs()
    val editors = PluginEditors()
    val slots = mutableMapOf<PluginSlot,PluginUi>()
    var workspaceId by mutableStateOf<String?>(null)
    val imageRequests = mutableMapOf<PluginImageKey,Deferred<Bitmap?>>()
    val images = object : LruCache<PluginImageKey,Bitmap>(24 * 1024 * 1024) {
        override fun sizeOf(key: PluginImageKey, value: Bitmap) = value.byteCount
    }

    fun leave() {
        active = null
        windows.sheets = emptyList()
    }

    fun runRpc(block: suspend () -> Unit) = scope.launch {
        runCatching { block() }.onFailure { if (it !is CancellationException) error(it.message ?: "插件请求失败") }
    }

    suspend fun call(method: String, id: String?, fields: JsonObjectBuilder.() -> Unit = {}) =
        endpoint.rpc("plugins.$method",host,buildJsonObject {
            put("plugin_id",id)
            fields()
        })

    fun dispatch(id: String, action: String, payload: JsonElement?, slot: String?, source: String = "slot") {
        if (action.isBlank()) return
        runRpc {
            call("dispatch_action",id) {
                put("action_id",action)
                put("payload",payload ?: JsonNull)
                put("source",source)
                slot?.let { put("slot",it) }
            }
        }
    }

    fun open(entry: PluginDrawerEntry) {
        val p = entry.plugin
        if (entry.action != null) {
            header(p, entry.action)
            return
        }
        leave()
        if (p.target == "main_view") active = p.id
        else p.target?.let { windows.show(PluginSlot(p.id, it)) }
    }

    fun header(p: PluginSummary, h: JsonObject) {
        val mode = h.str("mode")
        val slot = mode.takeIf { it in p.slots }
        slot?.let { windows.show(PluginSlot(p.id,it)) }
        dispatch(p.id,h.str("id"),null,slot,"header_action")
    }
}

@Composable
internal fun PluginBadge(b: JsonObject?) {
    val count = b?.num("count") ?: 0
    if (count > 0) Badge { Text(if (count > 99) "99+" else count.toString()) }
    else if (b?.flag("dot") == true) Badge()
}

@Composable
internal fun MobilePlugins.HeaderActions(
    plugins: List<PluginSummary>, actions: PluginActions, directLimit: Int = 1,
) {
    val entries = plugins.flatMap { plugin -> actions.headers(plugin).map { plugin to it } }
    if (entries.isEmpty()) return
    val palette = TetherPalette
    if (entries.size <= directLimit) {
        Row {
            for ((p,h) in entries) {
                IconButton({ header(p,h) }, Modifier.size(40.dp)) {
                    BadgedBox(badge = { PluginBadge(p.headerBadges.obj(h.str("id"))) }) {
                        PluginIcon(h.str("icon").ifBlank { p.icon }, palette.textPrimary, Modifier.size(19.dp),
                            h.str("label").ifBlank { p.name })
                    }
                }
            }
        }
    } else {
        var open by remember { mutableStateOf(false) }
        val hasBadge = entries.any { (p,h) ->
            val badge = p.headerBadges.obj(h.str("id"))
            badge != null && (badge.flag("dot") || badge.num("count") > 0)
        }
        Box {
            IconButton({ open = true }, Modifier.size(40.dp)) {
                BadgedBox(badge = { if (hasBadge) Badge() }) {
                    PluginIcon("blocks", palette.textPrimary, Modifier.size(19.dp), "插件操作")
                }
            }
            DropdownMenu(open, { open = false }) {
                entries.forEach { (p,h) ->
                    DropdownMenuItem(
                        text = { Text(h.str("label").ifBlank { p.name }, style = MaterialTheme.typography.bodyMedium) },
                        leadingIcon = { PluginIcon(h.str("icon").ifBlank { p.icon }, palette.textSecondary) },
                        trailingIcon = { PluginBadge(p.headerBadges.obj(h.str("id"))) },
                        onClick = { open = false; header(p,h) },
                    )
                }
            }
        }
    }
}

@Composable
private fun SurfaceTitle(plugin: PluginSummary, params: JsonObject?, modifier: Modifier) {
    val palette = TetherPalette
    Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
        PluginIcon(params?.str("icon")?.ifBlank { null } ?: plugin.icon, palette.textSecondary)
        Text(params?.str("title").orEmpty().ifBlank { plugin.name }, Modifier.weight(1f,fill = false),
            style = MaterialTheme.typography.titleMedium, color = palette.textPrimary,
            maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (params != null && params.str("badge").isNotBlank()) {
            Badge(containerColor = tone(params.str("badge_tone","danger")), contentColor = TetherPalette.accentFg) {
                Text(params.str("badge"))
            }
        }
    }
}

@Composable
internal fun MobilePlugins.CommandTabs(plugins: List<PluginSummary>) {
    val tabs = windows.params.filterKeys { it.slot == "command_tab" }
    if (tabs.isEmpty()) return
    Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 8.dp)) {
        for ((slot,params) in tabs) {
            val plugin = plugins.find { it.enabled && it.id == slot.id } ?: continue
            TextButton({ windows.show(slot) }) {
                SurfaceTitle(plugin,params,Modifier.widthIn(max = 224.dp))
            }
        }
    }
}

@Composable
internal fun MobilePlugins.Surfaces(
    c: EndpointState,
    workspace: String?,
    session: String?,
    forms: MutableList<PluginForm>,
    navigate: (PluginDestination) -> Unit,
) {
    val state = c.sessionState
    val connected = c.phase == ConnectionPhase.CONNECTED
    LaunchedEffect(this,c.authentication,connected,workspace,session,state.plugins.isNotEmpty(),active) {
        if (connected && state.plugins.isNotEmpty()) runRpc {
            endpoint.rpc("plugins.set_context",host,buildJsonObject {
                put("active_workspace_id",workspace)
                put("active_session_id",session)
            })
            workspaceId = workspace
        }
    }
    LaunchedEffect(this,c.authentication,connected,state.pendingSurfaces) {
        if (!connected || state.pendingSurfaces.isEmpty()) return@LaunchedEffect
        for (e in state.pendingSurfaces) {
            val slot = PluginSlot(e.id,e.kind)
            when {
                e.kind == "toast" -> error(e.params.str("message"))
                e.kind == "dialog" -> forms.add(PluginForm(e.params))
                e.kind == "navigate" -> e.destination()?.let(navigate)
                else -> windows.update(slot,e.params)
            }
        }
        endpoint.consumeSurfaces(host,state.pendingSurfaces.size)
    }
    windows.sheets.forEach { key ->
        val p = state.plugins.find { it.id == key.id && it.enabled } ?: return@forEach
        key(key) {
            val params = windows.params[key]
            val close = { windows.close(key) }
            val palette = TetherPalette
            val body: @Composable (Modifier) -> Unit = { bounds ->
                Column(bounds.fillMaxWidth().navigationBarsPadding().imePadding()) {
                    Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 6.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        SurfaceTitle(p,params,Modifier.weight(1f))
                        if (key.slot == "command_tab") TextButton({ windows.sheets = windows.sheets - key }) { Text("收起") }
                        TextButton(close) { Text("关闭") }
                    }
                    HorizontalDivider(color = palette.hairline)
                    Box(Modifier.weight(1f).fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp)) {
                        Slot(c,p,key.slot)
                    }
                }
            }
            if (key.slot in listOf("modal","command_tab")) {
                Dialog(close, DialogProperties(usePlatformDefaultWidth = false)) {
                    val width = when (params?.str("size")) {
                        "sm" -> 420.dp
                        "lg" -> 680.dp
                        "md" -> 540.dp
                        else -> if (key.slot == "modal") 540.dp else androidx.compose.ui.unit.Dp.Infinity
                    }
                    val bounds = if (width == androidx.compose.ui.unit.Dp.Infinity) Modifier.fillMaxSize()
                        else Modifier.padding(12.dp).widthIn(max = width).fillMaxHeight(.82f)
                    Surface(bounds.statusBarsPadding()) { body(Modifier.fillMaxHeight()) }
                }
            } else ModalBottomSheet(
                onDismissRequest = close,
                modifier = Modifier.statusBarsPadding(),
                sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
                containerColor = palette.surfaceBg,
                contentWindowInsets = { WindowInsets(0, 0, 0, 0) },
            ) {
                body(Modifier.fillMaxHeight(.86f))
            }
        }
    }
    if (connected) forms.firstOrNull()?.let { form ->
        key(form) { PluginDialog(form,state) { forms.remove(form) } }
    }
}

@Composable
internal fun MobilePlugins.PluginHostScreen(p: PluginSummary, c: EndpointState, actions: PluginActions, menu: () -> Unit) {
    key(p.id) {
        Column(Modifier.fillMaxSize().imePadding()) {
            val palette = TetherPalette
            val left = "left_sidebar" in p.slots
            val right = "right_panel" in p.slots
            ConversationHeader(p.name, menu, c.sessionState.pendingCount) {
                if (left) IconButton({ windows.show(PluginSlot(p.id,"left_sidebar")) }, Modifier.size(40.dp)) {
                    PluginIcon("panel-left", palette.textPrimary, Modifier.size(19.dp), "打开左侧栏")
                }
                HeaderActions(c.sessionState.plugins, actions, directLimit = if (left && right) 1 else 2)
                if (right) IconButton({ windows.show(PluginSlot(p.id,"right_panel")) }, Modifier.size(40.dp)) {
                    PluginIcon("panel-right", palette.textPrimary, Modifier.size(19.dp), "打开右侧栏")
                }
            }
            if ("main_header" in p.slots) {
                Box(Modifier.fillMaxWidth().background(palette.surfaceBg).padding(horizontal = 12.dp, vertical = 6.dp)) {
                    Slot(c,p,"main_header")
                }
                HorizontalDivider(color = palette.hairline)
            }
            Box(Modifier.weight(1f).fillMaxWidth()) { Slot(c,p,"main_view") }
        }
    }
}

@Composable
private fun MobilePlugins.Slot(c: EndpointState,p: PluginSummary,name: String) {
    val slot = PluginSlot(p.id,name)
    val run = c.sessionState.pluginRun(p.id)
    val ui = slots[slot]?.takeIf { it.run == run } ?: PluginUi(this,slot,run).also {
        editors.bind(p.id,run)
        slots[slot] = it
    }
    val connected = c.phase == ConnectionPhase.CONNECTED
    var attempt by remember(slot) { mutableIntStateOf(0) }
    var failure by remember(ui,connected,attempt) { mutableStateOf<String?>(null) }
    val web = name == "main_view" && p.webview != null
    val initialRun = remember(slot,connected,c.authentication,attempt) { run }
    LaunchedEffect(ui,connected,c.authentication,attempt) {
        if (!connected || (initialRun != run && p.state != "running")) return@LaunchedEffect
        runCatching {
            call("set_slot_visible",p.id) { put("slot",name); put("visible",true) }
            if (!web) endpoint.loadPluginViews(host,slot)
        }.onFailure { if (it !is CancellationException) failure = it.message ?: "插件视图加载失败" }
    }
    DisposableEffect(this,slot,connected) {
        onDispose {
            ui.drag = null
            if (connected && endpoint.state.value.phase == ConnectionPhase.CONNECTED) runRpc {
                call("set_slot_visible",p.id) { put("slot",name); put("visible",false) }
            }
        }
    }
    val root = c.sessionState.pluginViews[slot]
    var waitingTooLong by remember(slot,attempt,root,connected) { mutableStateOf(false) }
    LaunchedEffect(slot,attempt,root,connected) {
        if (connected && !web && root == null) {
            delay(15000)
            waitingTooLong = true
        }
    }
    val problem = failure ?: p.errorMessage?.takeIf { root == null }
        ?: if (waitingTooLong) "等待插件视图超时" else null
    if (problem != null) {
        Row {
            Text(problem,Modifier.weight(1f))
            TextButton({ attempt++ },enabled = connected) { Text("重试") }
        }
        return
    }
    if (web) {
        if (connected) PluginWebViewScreen(p,this)
        return
    }
    LaunchedEffect(ui,connected) {
        ui.sources.clear()
        ui.sourceLocks.clear()
        endpoint.liveEvents.collect { event ->
            val entry = (event.frame.payload as? SessionEventAppended)?.event
            if (event.hostKey == host && entry != null) ui.sources[entry.sessionId]?.let { history ->
                if (history.none { it.id == entry.id }) ui.sources[entry.sessionId] = history + entry
            }
        }
    }
    if (root == null) {
        CircularProgressIndicator(Modifier.size(24.dp))
        return
    }
    val scroll = when (name) {
        "main_view" -> p.rail?.str("main_layout") != "fixed"
        "main_header","command_tab" -> false
        else -> !root.flag("grow")
    }
    key(ui) {
        Column {
            if (ui.drag != null) Row(Modifier.fillMaxWidth().background(TetherPalette.accentSoft)) {
                Text("移动到高亮区域",Modifier.weight(1f).padding(12.dp))
                TextButton({ ui.drag = null }) { Text("取消") }
            }
            Column(if (scroll) Modifier.verticalScroll(rememberScrollState()) else Modifier) {
                val inset = name == "main_view" && root.nodes("children").none { it.str("kind") == "chat_composer" }
                ui.Node(root, if (inset) Modifier.padding(10.dp) else Modifier)
            }
        }
    }
}

@Composable
internal fun MobilePlugins.StatusItems(plugins: List<PluginSummary>, sessionId: String? = null) {
    val tag = sessionId != null
    val items = plugins.filter { it.enabled }.flatMap { p ->
        val entries = if (sessionId != null) listOfNotNull(p.sessionTags.obj(sessionId))
            else p.statusItems.filterIsInstance<JsonObject>()
        entries.map { p to it }
    }
    if (items.isEmpty()) return
    Row(Modifier.widthIn(max = if (tag) 108.dp else androidx.compose.ui.unit.Dp.Infinity)
        .horizontalScroll(rememberScrollState()).padding(horizontal = 4.dp),horizontalArrangement = Arrangement.spacedBy(5.dp)) {
        items.forEach { (p,item) ->
            val active = item.flag("active")
            val color = if (active) TetherPalette.accent else tone(item.str("tone","muted"))
            val shape = RoundedCornerShape(10.dp)
            val action = item.str("action_id")
            val icon = item.str("icon").takeIf { !tag || hasPluginIcon(it) }.orEmpty()
            val label = item.str("label")
            Row(Modifier.widthIn(max = if (tag) 86.dp else 180.dp)
                .clip(shape).background(TetherPalette.softBackground(color))
                .then(if (active) Modifier.border(1.dp, color.copy(alpha = .65f), shape) else Modifier)
                .semantics {
                    contentDescription = item.str("tooltip",label)
                    selected = active
                }
                .clickable(enabled = action.isNotEmpty()) {
                    val popover = !tag && p.headers.any { it.str("mode") == "popover" && it.str("id") == action }
                    if (popover) {
                        val slot = PluginSlot(p.id,"popover")
                        if (slot in windows.sheets) {
                            windows.sheets = windows.sheets - slot
                            return@clickable
                        }
                        windows.show(slot)
                    }
                    dispatch(p.id,action,item["payload"],if (popover) "popover" else null,
                        if (tag) "session_tag" else "status_item")
                }.padding(horizontal = 7.dp, vertical = if (tag) 3.dp else 5.dp),
                horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
                if (icon.isNotBlank()) PluginIcon(icon, color, Modifier.size(if (tag) 13.dp else 15.dp))
                if (!tag || icon.isBlank()) Text(label, color = color, style = MaterialTheme.typography.labelSmall,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}
