@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
package xyz.tether.mobile

import android.content.Context
import android.graphics.Bitmap
import androidx.compose.ui.unit.Dp
import android.util.LruCache
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Menu
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.*
import kotlinx.serialization.json.*

internal class MobilePlugins(
    val endpoint: RelayMacEndpoint,
    val host: String?,
    val scope: CoroutineScope,
    private val application: Context,
    val error: (String) -> Unit,
) {
    private val mounts = PluginMounts()
    private var webPage by mutableStateOf<PluginPage?>(null)
    val loadedWebPluginId get() = webPage?.takeIf { it.loaded && it.error == null }?.owner?.id
    private var webGeneration = 0
    private var lastTheme = JsonObject(emptyMap())
    val active get() = windows.active
    val windows = PluginWindows()
    val dialogs = PluginDialogs()
    val editors = PluginEditors()
    private val slots = mutableMapOf<PluginSlot, PluginUi>()
    var workspaceId by mutableStateOf<String?>(null)
    val imageRequests = mutableMapOf<PluginImageKey,Deferred<Bitmap?>>()
    val images = object : LruCache<PluginImageKey,Bitmap>(24 * 1024 * 1024) {
        override fun sizeOf(key: PluginImageKey, value: Bitmap) = value.byteCount
    }

    fun leave() = windows.leave()

    internal fun ui(slot: PluginSlot, run: PluginRun): PluginUi =
        slots[slot]?.takeIf { it.run == run } ?: PluginUi(this, slot, run).also {
            editors.bind(slot.id, run)
            slots[slot] = it
        }

    fun reconcile(c: EndpointState, layout: PluginLayout?, theme: JsonObject = lastTheme) {
        val changes = mounts.reconcile(c, layout)
        lastTheme = theme
        // 新位置先挂载，迁移中的插件不会因旧位置先隐藏而丢失页面上下文。
        for (slot in changes.mount) mount(c, slot)
        for (slot in changes.unmount) {
            slots[slot]?.let { it.drag = null; it.attempt++ }
            if (host == c.hostKey) runRpc { call("set_slot_visible", slot.id) { put("slot", slot.slot); put("visible", false) } }
        }
        if (changes.webChanged) {
            webPage?.destroy()
            webPage = changes.web?.let { PluginPage(it, this, application, ++webGeneration, theme) }
            webPage?.start()
            if (changes.deactivate && host == c.hostKey) runRpc { call("webview_activate", null) }
        } else webPage?.updateTheme(theme)
    }

    internal fun mount(c: EndpointState, slot: PluginSlot) {
        val state = c.sessionState
        val ui = ui(slot, state.pluginRun(slot.id))
        val web = state.plugins.first { it.id == slot.id }.usesWebView(slot.slot)
        ui.failure = null
        ui.attempt++
        val attempt = ui.attempt
        scope.launch {
            runCatching {
                call("set_slot_visible", slot.id) { put("slot", slot.slot); put("visible", true) }
                if (!web && slots[slot] === ui && endpoint.state.value.authentication == c.authentication && ui.attempt == attempt)
                    endpoint.loadPluginViews(host, slot)
            }.onFailure {
                if (it !is CancellationException && ui.attempt == attempt && endpoint.state.value.authentication == c.authentication)
                    ui.failure = it.message ?: "插件视图加载失败"
            }
        }
    }

    fun rebuildWeb(old: PluginPage) {
        if (webPage !== old) return
        old.destroy()
        webPage = PluginPage(old.owner, this, application, ++webGeneration, lastTheme)
        webPage?.start()
    }

    @Composable
    internal fun WebContent(slot: PluginSlot, layout: PluginLayout) {
        val page = webPage
        when {
            slot != layout.webSlot -> Text("当前网页已在另一面板打开", color = TetherPalette.textSecondary)
            page != null && page.owner.id == slot.id -> key(page) { PluginWebViewScreen(page) }
            else -> CircularProgressIndicator(Modifier.size(24.dp))
        }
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

    fun open(entry: PluginDrawerEntry, expanded: Boolean) {
        val p = entry.plugin
        if (!p.enabled) return
        if (entry.action != null) {
            header(p, entry.action)
            return
        }
        if (p.target == "main_view") windows.openMain(p, expanded)
        else p.target?.let { windows.show(PluginSlot(p.id, it)) }
    }

    fun header(p: PluginSummary, h: JsonObject) {
        val mode = h.str("mode")
        val slot = mode.takeIf { it in p.slots }
        if (slot == "main_view") windows.openMain(p, false)
        else slot?.let { windows.show(PluginSlot(p.id,it)) }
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
private fun PluginUi.DirectoryButton() {
    val menu = directory.current ?: return
    var open by remember(menu.anchor) { mutableStateOf(false) }
    Box {
        TouchIconButton({ open = true }, Modifier.width(40.dp)) {
            PluginIcon("list-checks", TetherPalette.textPrimary, Modifier.size(20.dp), "消息目录")
        }
        DropdownMenu(open, { open = false }, Modifier.widthIn(max = 320.dp)) {
            menu.entries.forEach { entry ->
                DropdownMenuItem(
                    text = { Text(entry.str("preview"), maxLines = 2, overflow = TextOverflow.Ellipsis) },
                    onClick = {
                        open = false
                        menu.select(entry)
                    },
                )
            }
        }
    }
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
                TouchIconButton({ header(p,h) }, Modifier.width(40.dp)) {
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
            TouchIconButton({ open = true }, Modifier.width(40.dp)) {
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
    Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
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
    Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp)) {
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
    drawerActive: Boolean,
    layout: PluginLayout,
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
    for ((slot, place) in layout.positions) {
        if (place != SlotPlace.Modal && place != SlotPlace.Dialog && place != SlotPlace.Sheet) continue
        key(slot) {
            val close = { windows.close(slot) }
            if (place == SlotPlace.Sheet) {
                ModalBottomSheet(
                    onDismissRequest = close, modifier = Modifier.statusBarsPadding(),
                    sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
                    containerColor = TetherPalette.surfaceBg, contentWindowInsets = { WindowInsets(0) },
                ) {
                    Panel(c, layout, slot, Modifier.fillMaxWidth().fillMaxHeight(.86f)
                        .navigationBarsPadding().padding(bottom = 8.dp))
                }
            } else {
                val width = when (windows.params[slot]?.str("size")) {
                    "sm" -> 420.dp
                    "lg" -> 680.dp
                    "full" -> Dp.Infinity
                    else -> 540.dp
                }
                Dialog(close, DialogProperties(usePlatformDefaultWidth = false)) {
                    Surface(Modifier.safeDrawingPadding().padding(12.dp).widthIn(max = width).fillMaxWidth()
                        .fillMaxHeight(if (width == Dp.Infinity) 1f else .86f),
                        shape = MaterialTheme.shapes.large, color = TetherPalette.surfaceBg) {
                        Panel(c, layout, slot, Modifier.fillMaxSize())
                    }
                }
            }
        }
    }
    if (connected && !drawerActive) forms.firstOrNull()?.let { form ->
        key(form) { PluginDialog(form,state) { forms.remove(form) } }
    }
}

@Composable
internal fun MobilePlugins.Panel(c: EndpointState, layout: PluginLayout, slot: PluginSlot, modifier: Modifier) {
    val p = c.sessionState.plugins.first { it.id == slot.id }
    val palette = TetherPalette
    val params = windows.params[slot]
    val background = if (slot.slot == "left_sidebar") palette.sidebarBg else palette.surfaceBg
    key(slot) {
        Column(modifier.background(background).imePadding()) {
            val slotUi = ui(slot, c.sessionState.pluginRun(p.id))
            val showHeader = when (slot.slot) {
                "popover" -> p.popoverHeader
                "right_panel" -> when {
                    p.panelHeader || p.state != "running" || slotUi.failure != null -> true
                    p.usesWebView(slot.slot) -> c.phase != ConnectionPhase.CONNECTED ||
                        layout.webSlot != slot || loadedWebPluginId != p.id
                    else -> c.sessionState.pluginViews[slot] == null
                }
                else -> true
            }
            if (showHeader) {
                Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    SurfaceTitle(p, params, Modifier.weight(1f))
                    slotUi.DirectoryButton()
                    if (slot.slot == "command_tab") TextButton({ windows.collapseTab() }, Modifier.heightIn(min = 48.dp)) { Text("收起") }
                    TouchIconButton({ windows.close(slot) }) {
                        PluginIcon("x", palette.textSecondary, Modifier.size(20.dp), "关闭")
                    }
                }
                HorizontalDivider(color = palette.hairline)
            }
            Box(Modifier.weight(1f).fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp)) {
                Slot(c, p, slot.slot, layout)
            }
        }
    }
}

@Composable
internal fun MobilePlugins.PluginHostScreen(
    p: PluginSummary, c: EndpointState, actions: PluginActions, layout: PluginLayout, menu: (() -> Unit)?,
) {
    key(p.id) {
        Column(Modifier.fillMaxSize()) {
            val palette = TetherPalette
            val left = "left_sidebar" in p.slots && p.sidebarMode == "plugin"
            val right = "right_panel" in p.slots
            val hidden = p.rail?.flag("hide_host_header") == true
            val tools: @Composable () -> Unit = {
                ui(PluginSlot(p.id, "main_view"), c.sessionState.pluginRun(p.id)).DirectoryButton()
                HeaderActions(c.sessionState.plugins, actions, directLimit = if (left && right) 1 else 2)
                if (right) TouchIconButton({
                    val slot = PluginSlot(p.id, "right_panel")
                    if (windows.right == slot) windows.close(slot) else windows.show(slot)
                }, Modifier.width(40.dp)) { PluginIcon("panel-right", palette.textPrimary, Modifier.size(20.dp), "切换右侧栏") }
            }
            if (hidden && (menu != null || right || c.sessionState.plugins.any { actions.headers(it).isNotEmpty() })) {
                // 仅保留宿主导航与插件工具，正文标题由插件绘制。
                Row(
                    Modifier.fillMaxWidth().height(46.dp).background(palette.railBg).padding(horizontal = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (menu != null) TouchIconButton(menu, Modifier.width(42.dp)) {
                        BadgedBox(badge = { PendingBadge(c.sessionState.pendingCount) }) {
                            Icon(Icons.Filled.Menu, "工作区抽屉", Modifier.size(21.dp), palette.textPrimary)
                        }
                    }
                    Spacer(Modifier.weight(1f))
                    tools()
                }
            } else if (!hidden) {
                ConversationHeader(p.name, menu, c.sessionState.pendingCount, actions = tools)
            }
            if (layout.at(SlotPlace.Header) != null) {
                Box(Modifier.fillMaxWidth().background(palette.surfaceBg).padding(horizontal = 6.dp, vertical = 4.dp)) {
                    Slot(c, p, "main_header", layout)
                }
                HorizontalDivider(color = palette.hairline)
            }
            Box(Modifier.weight(1f).fillMaxWidth()) { Slot(c, p, "main_view", layout) }
        }
    }
}

@Composable
private fun MobilePlugins.Slot(c: EndpointState, p: PluginSummary, name: String, layout: PluginLayout) {
    val slot = PluginSlot(p.id, name)
    val ui = ui(slot, c.sessionState.pluginRun(p.id))
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        CompositionLocalProvider(LocalSlotMaxWidth provides maxWidth) {
            key(ui) { RenderSlot(c, p, ui, layout) }
        }
    }
}

@Composable
private fun MobilePlugins.RenderSlot(c: EndpointState, p: PluginSummary, ui: PluginUi, layout: PluginLayout) {
    val slot = ui.slot
    val name = slot.slot
    val connected = c.phase == ConnectionPhase.CONNECTED
    val dockInset = pluginSlotDockInset(name, LocalFloatingDockInset.current)
    val web = p.usesWebView(name)
    val root = c.sessionState.pluginViews[slot]
    val attempt = ui.attempt
    var waitingTooLong by remember(attempt, root, connected) { mutableStateOf(false) }
    LaunchedEffect(attempt, root, connected, web) {
        if (connected && !web && root == null) {
            delay(15000)
            waitingTooLong = true
        }
    }
    val problem = ui.failure ?: p.errorMessage?.takeIf { root == null }
        ?: if (waitingTooLong) "等待插件视图超时" else null
    if (problem != null) {
        Row {
            Text(problem,Modifier.weight(1f))
            TextButton({ mount(c, slot) },enabled = connected) { Text("重试") }
        }
        return
    }
    if (web) {
        if (connected) Box(Modifier.fillMaxSize().padding(bottom = dockInset)) { WebContent(slot, layout) }
        return
    }
    LaunchedEffect(ui, connected, c.authentication) {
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
    val floatingChat = root.hasFloatingChatLayout()
    val composer = root.nodes("children").any { it.str("kind") == "chat_composer" }
    val scroll = !floatingChat && !composer && when (name) {
        "main_view" -> p.rail?.str("main_layout") != "fixed"
        "main_header","command_tab" -> false
        else -> !root.flag("grow")
    }
    key(ui) {
        Column(if (floatingChat) Modifier.fillMaxSize() else Modifier) {
            if (ui.drag != null) Row(Modifier.fillMaxWidth().background(TetherPalette.insetBg)) {
                Text("移动到高亮区域",Modifier.weight(1f).padding(12.dp))
                TextButton({ ui.drag = null }) { Text("取消") }
            }
            // 浮空聊天布局让时间线铺满到底部边缘，由时间线内部避让浮空输入卡和底栏。
            val viewport = when {
                floatingChat -> Modifier.weight(1f).fillMaxWidth()
                scroll -> Modifier.verticalScroll(rememberScrollState()).padding(bottom = dockInset)
                else -> Modifier.padding(bottom = dockInset)
            }
            Column(viewport) {
                val inset = name == "main_view" && p.rail?.flag("hide_host_header") != true && !composer && !floatingChat
                ui.Node(
                    root,
                    when {
                        floatingChat -> Modifier.fillMaxSize()
                        inset -> Modifier.padding(10.dp)
                        else -> Modifier
                    },
                )
            }
        }
    }
}

@Composable
internal fun MobilePlugins.StatusItems(plugins: List<PluginSummary>, sessionId: String? = null) {
    val tag = sessionId != null
    val items = pluginStatusItems(plugins, sessionId)
    if (items.isEmpty()) return
    val scroll = rememberScrollState()
    val canvas = TetherPalette.canvasBg
    if (!tag) HorizontalDivider(color = TetherPalette.hairline)
    Row(
        Modifier.widthIn(max = if (tag) 88.dp else Dp.Infinity)
            .drawWithContent {
                drawContent()
                if (!tag && scroll.canScrollForward) {
                    drawRect(Brush.horizontalGradient(listOf(canvas.copy(alpha = 0f), canvas),
                        startX = size.width - 14.dp.toPx(), endX = size.width))
                }
            }
            .horizontalScroll(scroll).padding(horizontal = if (tag) 0.dp else 6.dp),
        horizontalArrangement = Arrangement.spacedBy(if (tag) 4.dp else 5.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        items.forEach { (p,item) ->
            val active = item.flag("active")
            val color = if (active) TetherPalette.accentFg else tone(item.str("tone","muted"))
            val shape = RoundedCornerShape(if (tag) 6.dp else 8.dp)
            val action = item.str("action_id")
            val icon = item.str("icon").takeIf { !tag || hasPluginIcon(it) }.orEmpty()
            val label = item.str("label")
            Row(Modifier.widthIn(max = if (tag) 86.dp else 180.dp)
                .semantics {
                    contentDescription = item.str("tooltip",label)
                    selected = active
                }
                .padding(vertical = if (tag) 1.dp else 6.dp).clip(shape)
                .background(if (active) TetherPalette.button else TetherPalette.softBackground(color))
                .clickable(enabled = action.isNotEmpty()) {
                    val popover = !tag && p.headers.any { it.str("mode") == "popover" && it.str("id") == action }
                    if (popover) {
                        val slot = PluginSlot(p.id,"popover")
                        if (windows.right == slot) {
                            windows.close(slot)
                            return@clickable
                        }
                        windows.show(slot)
                    }
                    dispatch(p.id,action,item["payload"],if (popover) "popover" else null,
                        if (tag) "session_tag" else "status_item")
                }.heightIn(min = if (tag) 21.dp else 27.dp)
                .padding(horizontal = if (tag) 6.dp else 5.dp),
                horizontalArrangement = Arrangement.spacedBy(3.dp), verticalAlignment = Alignment.CenterVertically) {
                if (icon.isNotBlank()) PluginIcon(icon, color, Modifier.size(if (tag) 13.dp else 12.dp))
                if (!tag || icon.isBlank()) Text(label, color = color,
                    style = MaterialTheme.typography.labelSmall,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}
