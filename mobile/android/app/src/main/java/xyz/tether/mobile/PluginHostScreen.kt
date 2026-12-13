@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
package xyz.tether.mobile

import android.graphics.Bitmap
import android.util.LruCache
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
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

    fun open(p: PluginSummary) {
        leave()
        when {
            p.target == "main_view" -> active = p.id
            p.rail != null && p.target != null -> windows.show(PluginSlot(p.id,requireNotNull(p.target)))
            p.headers.isNotEmpty() -> header(p,p.headers.first())
            else -> p.target?.let { windows.show(PluginSlot(p.id,it)) }
        }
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
    if (b != null && (b.flag("dot") || b.num("count") > 0))
        Badge { Text(b.num("count").takeIf { it > 0 }?.toString() ?: "•") }
}

@Composable
internal fun MobilePlugins.HeaderActions(plugins: List<PluginSummary>, owner: String?) {
    Row(Modifier.widthIn(max = 116.dp).horizontalScroll(rememberScrollState())) {
        for (p in plugins.filter { it.enabled }) for (h in p.headers) {
            val scopes = (if (h.str("mode") == "popover") p.popoverScope else p.panelScope)
                .orEmpty().ifEmpty { listOf(if ("main_view" in p.slots) "own_main_view" else "command") }
            if ("all" in scopes || (owner == null && "command" in scopes) || (owner == p.id && "own_main_view" in scopes)) {
                IconButton({ header(p,h) }, Modifier.semantics { contentDescription = h.str("label",p.name) }) {
                    BadgedBox(badge = { PluginBadge(p.headerBadges.obj(h.str("id"))) }) {
                        Text(pluginGlyph(h.str("icon")), style = MaterialTheme.typography.titleLarge)
                    }
                }
            }
        }
    }
}

@Composable
private fun SurfaceTitle(plugin: PluginSummary, params: JsonObject?, modifier: Modifier) {
    Row(modifier,verticalAlignment = androidx.compose.ui.Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        val icon = params?.str("icon")?.ifBlank { null } ?: plugin.icon
        if (!icon.isNullOrBlank()) Text(pluginGlyph(icon))
        Text(params?.str("title").orEmpty().ifBlank { plugin.name },
            Modifier.weight(1f,fill = false),maxLines = 1,
            overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
        if (params != null && params.str("badge").isNotBlank()) {
            Badge(containerColor = tone(params.str("badge_tone","danger"))) { Text(params.str("badge")) }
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
            val body = @Composable {
                Column(Modifier.fillMaxSize().imePadding().padding(horizontal = 12.dp)) {
                    Row {
                        SurfaceTitle(p,params,Modifier.weight(1f).padding(12.dp))
                        if (key.slot == "command_tab") TextButton({ windows.sheets = windows.sheets - key }) { Text("收起") }
                        TextButton(close) { Text("关闭") }
                    }
                    Slot(c,p,key.slot)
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
                    Surface(bounds) { body() }
                }
            } else ModalBottomSheet(close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) { body() }
        }
    }
    if (connected) forms.firstOrNull()?.let { form ->
        key(form) { PluginDialog(form,state) { forms.remove(form) } }
    }
}

@Composable
internal fun MobilePlugins.PluginHostScreen(p: PluginSummary, c: EndpointState, menu: () -> Unit) {
    key(p.id) {
        Column(Modifier.fillMaxSize().imePadding()) {
            TopAppBar(title = { Text(p.name,maxLines = 1) }, navigationIcon = {
                IconButton(menu) { Text("☰") }
            }, actions = {
                if ("left_sidebar" in p.slots) IconButton({ windows.show(PluginSlot(p.id,"left_sidebar")) }) { Text("◧") }
                HeaderActions(c.sessionState.plugins,p.id)
                if ("right_panel" in p.slots) IconButton({ windows.show(PluginSlot(p.id,"right_panel")) }) { Text("◨") }
            }, windowInsets = WindowInsets(0,0,0,0))
            if ("main_header" in p.slots) Box(Modifier.fillMaxWidth().heightIn(max = 64.dp)) {
                Slot(c,p,"main_header")
            }
            Box(Modifier.weight(1f).fillMaxWidth().padding(horizontal = 8.dp)) { Slot(c,p,"main_view") }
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
                ui.Node(root)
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
            val color = tone(item.str("tone","muted"))
            val action = item.str("action_id")
            val icon = pluginGlyph(item.str("icon")).takeUnless { it == "◇" }
            val label = item.str("label")
            val text = if (tag) icon ?: label else listOfNotNull(icon,label).joinToString(" ")
            val shape = androidx.compose.foundation.shape.RoundedCornerShape(10.dp)
            Text(text,Modifier.widthIn(max = if (tag) 86.dp else 180.dp)
                .background(color.copy(alpha = .12f),shape)
                .semantics { contentDescription = item.str("tooltip",label) }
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
                }.padding(horizontal = 8.dp,vertical = 5.dp),
                color = color,style = MaterialTheme.typography.labelSmall,maxLines = 1,
                overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
        }
    }
}
