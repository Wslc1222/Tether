package xyz.tether.mobile

import androidx.compose.runtime.*
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

internal fun JsonObject.str(k: String, fallback: String = "") = (get(k) as? JsonPrimitive)?.contentOrNull ?: fallback
internal fun JsonObject.flag(k: String, fallback: Boolean = false) = (get(k) as? JsonPrimitive)?.booleanOrNull ?: fallback
internal fun JsonObject.num(k: String, fallback: Int = 0) = str(k).toFloatOrNull()?.toInt() ?: fallback
internal fun JsonObject.obj(k: String) = get(k) as? JsonObject
internal fun JsonObject.arr(k: String) = get(k) as? JsonArray ?: JsonArray(emptyList())
internal fun JsonObject.nodes(k: String) = arr(k).filterIsInstance<JsonObject>()
internal fun JsonObject.merge(fields: JsonObjectBuilder.() -> Unit) = buildJsonObject {
    this@merge.forEach { (k,v) -> put(k,v) }
    fields()
}

@Serializable
data class PluginViewContext(
    @SerialName("workspace_id") val workspaceId: String? = null,
    @SerialName("session_id") val sessionId: String? = null,
    @SerialName("runner_ids") val runnerIds: List<String> = emptyList(),
)

@Serializable
data class PluginSummary(
    val id: String,
    val name: String = "",
    val version: String = "",
    val description: String? = null,
    val icon: String? = null,
    val enabled: Boolean = false,
    val state: String = "stopped",
    @SerialName("error_message") val errorMessage: String? = null,
    @SerialName("has_entry") val hasEntry: Boolean = false,
    val slots: List<String> = emptyList(),
    val entries: JsonObject = JsonObject(emptyMap()),
    val webview: JsonObject? = null,
    @SerialName("view_context") val viewContext: PluginViewContext? = null,
    @SerialName("right_panel_width") val panelWidth: Int? = null,
    @SerialName("panel_header") val panelHeader: Boolean = true,
    @SerialName("popover_header") val popoverHeader: Boolean = true,
    @SerialName("popover_size") val popoverSize: String? = null,
    @SerialName("rail_badge") val railBadge: JsonObject? = null,
    @SerialName("header_badges") val headerBadges: JsonObject = JsonObject(emptyMap()),
    @SerialName("status_items") val statusItems: JsonArray = JsonArray(emptyList()),
    @SerialName("session_tags") val sessionTags: JsonObject = JsonObject(emptyMap()),
) {
    val rail get() = entries.obj("rail")
    val headers get() = entries.nodes("header_actions")
    val target get() = rail?.str("target") ?: listOf("main_view","right_panel","popover","command_tab","modal","left_sidebar","settings_section").firstOrNull { it in slots }
}

internal fun pluginStatusItems(plugins: List<PluginSummary>, sessionId: String?) =
    plugins.filter { it.enabled }.flatMap { p ->
        val entries = if (sessionId != null) listOfNotNull(p.sessionTags.obj(sessionId))
            else p.statusItems.filterIsInstance<JsonObject>()
        entries.map { p to it }
    }

internal data class PluginDrawerEntry(val plugin: PluginSummary, val action: JsonObject? = null)

internal class PluginActions(private val owner: PluginSummary?, command: Set<String> = emptySet()) {
    // 主视图未上报时没有任何业务能力，不能沿用后台会话。
    private val context = if (owner == null) command else buildSet {
        val focus = owner.viewContext
        if (focus?.workspaceId != null) add("workspace")
        if (focus?.sessionId != null) add("session")
        if (!focus?.runnerIds.isNullOrEmpty()) add("runners")
    }

    fun headers(plugin: PluginSummary): List<JsonObject> {
        if (!plugin.enabled) return emptyList()
        return plugin.headers.filter { action ->
            val requires = action.arr("requires")
            when {
                action.str("placement") == "system" -> true
                "main_view" in plugin.slots && requires.isEmpty() -> owner?.id == plugin.id
                owner != null && (!owner.enabled || owner.rail?.flag("context_actions") != true) -> false
                else -> requires.all { it.jsonPrimitive.content in context }
            }
        }
    }

    companion object {
        fun railEntry(plugin: PluginSummary): Pair<PluginSummary, JsonObject>? =
            if (plugin.enabled) plugin.rail?.let { plugin to it } else null
    }

    fun drawerEntry(plugin: PluginSummary, hasRail: Boolean = false): PluginDrawerEntry? {
        if (!plugin.enabled || (hasRail && plugin.rail != null)) return null
        if (plugin.rail != null || plugin.target == "main_view" || plugin.headers.isEmpty()) {
            return plugin.target?.let { PluginDrawerEntry(plugin) }
        }
        return headers(plugin).firstOrNull()?.let { PluginDrawerEntry(plugin, it) }
    }
}

data class PluginSlot(val id: String, val slot: String)

internal fun PluginSummary.usesWebView(slot: String): Boolean {
    val web = webview ?: return false
    val targets = web.arr("slots")
    return if (targets.isEmpty()) slot == "main_view" else JsonPrimitive(slot) in targets
}

internal val PluginSummary.sidebarMode: String
    get() = rail?.str("sidebar_mode").orEmpty().ifBlank { if ("left_sidebar" in slots) "plugin" else "sessions" }

internal enum class SlotPlace { Main, Header, Left, Right, Tab, Stage, Drawer, Sheet, Dialog, Modal }

internal data class PluginLayout(
    val panes: PaneLayoutSpec,
    val positions: Map<PluginSlot, SlotPlace>,
    val webSlot: PluginSlot?,
) {
    fun at(place: SlotPlace) = positions.entries.firstOrNull { it.value == place }?.key
}

// params 保留后台标签的元数据。焦点不依赖窗口尺寸，只有 layout 决定槽位在哪里绘制。
internal class PluginWindows {
    val commandPane = SupportingPaneState()
    var pane = commandPane
    var active by mutableStateOf<String?>(null)
        private set
    var params by mutableStateOf(emptyMap<PluginSlot, JsonObject>())
        private set
    var tab by mutableStateOf<PluginSlot?>(null)
        private set
    private var left by mutableStateOf<PluginSlot?>(null)
    private var sidebarRequested by mutableStateOf(false)
    private var modal by mutableStateOf<PluginSlot?>(null)
    val right get() = (pane.target as? SupportingPaneTarget.PluginSlotPane)?.slot

    fun dismissSidebar() { left = null }

    fun leave() {
        active = null
        left = null
        modal = null
        tab = null
        pane.clear()
        params = params.filterKeys { it.slot == "command_tab" }
    }

    fun openMain(plugin: PluginSummary, expanded: Boolean) {
        leave()
        active = plugin.id
        if (expanded && plugin.sidebarMode == "plugin" && "left_sidebar" in plugin.slots) {
            left = PluginSlot(plugin.id, "left_sidebar")
            sidebarRequested = false
        }
    }

    fun update(slot: PluginSlot, data: JsonObject) {
        if (!data.flag("open", true)) return close(slot)
        val previous = params[slot]
        val next = if (slot.slot == "command_tab" && previous != null) JsonObject(previous + data) else data
        params = params + (slot to next)
        if (data.flag("focus", true)) show(slot)
    }

    fun collapseTab() { tab = null }

    fun toggleSidebar(slot: PluginSlot, layout: PluginLayout) {
        if (slot in layout.positions) return close(slot)
        // 用户主动展开被挤掉的左栏时，只有主区无法同时容纳两栏才让出右栏。
        if (layout.at(SlotPlace.Right) != null && layout.panes.mainWidth < MIN_MAIN_PANE_WIDTH + 264.dp) {
            right?.let(::close)
        }
        show(slot)
    }

    fun close(slot: PluginSlot) {
        params = params - slot
        when (slot.slot) {
            "command_tab" -> if (tab == slot) collapseTab()
            "left_sidebar" -> if (left == slot) left = null
            "right_panel", "popover" -> pane.close(SupportingPaneTarget.PluginSlotPane(slot))
            else -> if (modal == slot) modal = null
        }
    }

    fun show(slot: PluginSlot) {
        if (slot !in params) params = params + (slot to buildJsonObject {})
        when (slot.slot) {
            "command_tab" -> {
                if (active != null) leave() // 只有明确聚焦的标签才切回指挥台。
                right?.let(::close)
                // 关闭浮层可能恢复同插件的右栏。即使它仍被检查器遮挡，也要从恢复目标中移除。
                close(PluginSlot(slot.id, "right_panel"))
                close(PluginSlot(slot.id, "popover"))
                tab = slot
            }
            "left_sidebar" -> { left = slot; sidebarRequested = true }
            "right_panel", "popover" -> {
                if (tab?.id == slot.id) collapseTab()
                if (slot.slot == "right_panel") right?.takeIf { it.id == slot.id && it.slot == "popover" }?.let(::close)
                pane.open(SupportingPaneTarget.PluginSlotPane(slot))
            }
            else -> modal = slot
        }
    }

    fun layout(
        width: Dp, plugins: List<PluginSummary>, sessionsVisible: Boolean, drawerOpen: Boolean = false,
    ): PluginLayout {
        val enabled = plugins.filter { it.enabled }.associateBy { it.id }
        val main = enabled[active]
        fun available(key: PluginSlot) = enabled[key.id]?.slots?.contains(key.slot) == true
        val sidebar = left?.takeIf { (main == null || it.id == main.id && main.sidebarMode == "plugin") && available(it) }
        val panel = right?.takeIf(::available)
        val focusedTab = tab?.takeIf { main == null && available(it) }
        val expanded = windowClassForWidth(width) == TetherWindowClass.Expanded
        val supporting = when {
            panel != null -> pane.target
            expanded && main == null && focusedTab == null && pane.target is SupportingPaneTarget.SessionInspector -> pane.target
            else -> SupportingPaneTarget.None
        }
        val panes = computePaneLayout(
            width, sessionsVisible = sessionsVisible && (main == null || main.sidebarMode == "sessions"),
            pluginLeftOpen = sidebar != null, supportingPane = supporting,
            rightPaneWidth = (panel?.let { enabled[it.id]?.panelWidth } ?: 360).coerceIn(320, 520).dp,
        )
        val positions = buildMap {
            // 独立窗口会抢先消费系统返回。在抽屉收起前保留请求，不挂载被遮挡的槽位。
            val overlayLeft = sidebar != null && sidebarRequested && panes.dockedLeft == LeftPane.None &&
                panes.supportingPlacement != SupportingPanePlacement.Docked
            val deferOverlay = overlayLeft || drawerOpen && panes.dockedLeft == LeftPane.None
            val stage = !deferOverlay && panel != null && panes.windowClass == TetherWindowClass.Compact
            if (main != null && !stage) {
                put(PluginSlot(main.id, "main_view"), SlotPlace.Main)
                if ("main_header" in main.slots) put(PluginSlot(main.id, "main_header"), SlotPlace.Header)
            }
            if (focusedTab != null && !stage) put(focusedTab, SlotPlace.Tab)
            if (sidebar != null) {
                if (panes.dockedLeft == LeftPane.Plugin) put(sidebar, SlotPlace.Left)
                else if (overlayLeft) put(sidebar, SlotPlace.Drawer)
            }
            if (panel != null && (!deferOverlay || panes.supportingPlacement == SupportingPanePlacement.Docked)) put(panel, when {
                panes.supportingPlacement == SupportingPanePlacement.Docked -> SlotPlace.Right
                panes.windowClass == TetherWindowClass.Medium -> SlotPlace.Dialog
                panes.windowClass == TetherWindowClass.Compact -> SlotPlace.Stage
                else -> SlotPlace.Sheet
            })
            if (!deferOverlay) modal?.takeIf(::available)?.let { put(it, SlotPlace.Modal) }
        }
        val web = positions.keys.lastOrNull { enabled.getValue(it.id).usesWebView(it.slot) }
        return PluginLayout(panes, positions, web)
    }
}

internal data class WebOwner(val id: String, val authentication: Long, val run: PluginRun, val entry: String)
internal data class MountChanges(
    val mount: Set<PluginSlot>,
    val unmount: Set<PluginSlot>,
    val web: WebOwner?,
    val webChanged: Boolean,
    val deactivate: Boolean,
)

/** 每个连接统一对比可见集合。位置变化不会重置挂载，换代时旧视口已由桥接释放。 */
internal class PluginMounts {
    private var authentication: Long? = null
    private var mounted = emptyMap<PluginSlot, PluginRun>()
    private var web: WebOwner? = null

    fun reconcile(c: EndpointState, layout: PluginLayout?): MountChanges {
        val auth = c.authentication.takeIf { c.phase == ConnectionPhase.CONNECTED }
        val state = c.sessionState
        val same = auth != null && auth == authentication
        val before = if (same) mounted else emptyMap()
        val visible = if (auth != null && layout != null) layout.positions.keys else emptySet()
        val next = visible.associateWith { state.pluginRun(it.id) }
        val mount = visible.filterTo(mutableSetOf()) { slot ->
            val previous = before[slot]
            previous == null || previous != next[slot] && (previous.snapshot != state.snapshotGeneration ||
                previous.stream != state.streamId || state.plugins.any { it.id == slot.id && it.state == "running" })
        }
        val owner = layout?.webSlot?.takeIf { it in visible }?.let { slot ->
            val plugin = state.plugins.first { it.id == slot.id }
            val run = next.getValue(slot)
            val entry = plugin.webview?.str("entry") ?: return@let null
            when {
                plugin.state == "crashed" -> null
                plugin.state == "stopped" && slot !in mount && web?.run != run -> null
                else -> WebOwner(slot.id, c.authentication, run, entry)
            }
        }
        val changes = MountChanges(mount, before.keys - visible, owner, web != owner, same && web != null && owner == null)
        mounted = next
        authentication = auth
        web = owner
        return changes
    }
}

@Serializable
data class PluginEvent(
    @SerialName("plugin_id") val id: String,
    val plugin: PluginSummary? = null,
    val change: String = "",
    val slot: String = "",
    val root: JsonObject? = null,
    val key: String = "",
    val node: JsonObject? = null,
    val kind: String = "",
    val event: String = "",
    val params: JsonObject = JsonObject(emptyMap()),
) : EventPayload

internal sealed interface PluginDestination {
    data class Command(val sessionId: String?) : PluginDestination
    data class MainView(val pluginId: String) : PluginDestination
    data object Hosts : PluginDestination
    data object Plugins : PluginDestination
}

internal fun PluginEvent.destination(): PluginDestination? {
    if (kind != "navigate") return null
    val view = params.str("view")
    val id = view.removePrefix("plugin:").takeIf { view.startsWith("plugin:") && it.isNotBlank() }
        ?: params.str("plugin_id").takeIf { it.isNotBlank() }
    return when {
        view == "command" -> PluginDestination.Command(params.str("session_id").takeIf { it.isNotBlank() })
        view == "settings" -> PluginDestination.Hosts
        view == "plugins" -> PluginDestination.Plugins
        id != null -> PluginDestination.MainView(id)
        else -> null
    }
}

// 只遍历节点容器，避免修改 payload 或 key_value 数据。
internal fun patchUiNodeByKey(root: JsonObject, key: String, replacement: JsonObject): JsonObject {
    if (root.str("key") == key && key.isNotEmpty()) return replacement
    val fields = when (root.str("kind")) {
        "chat_timeline" -> listOf("header","items","footer","empty_state")
        "chat_message" -> listOf("actions","tags")
        "chat_composer" -> listOf("controls","leading_actions","trailing_actions","footer")
        "tabs" -> listOf("tabs")
        "approval","question" -> listOf("extra_actions")
        else -> listOf("children")
    }
    for (field in fields) {
        when (val value = root[field]) {
            is JsonObject -> {
                val patched = patchUiNodeByKey(value,key,replacement)
                if (patched !== value) return root.merge { put(field,patched) }
            }
            is JsonArray -> value.forEachIndexed { i, child ->
                if (child is JsonObject) {
                    val patched = patchUiNodeByKey(child,key,replacement)
                    if (patched !== child) return root.merge {
                        put(field,JsonArray(value.toMutableList().apply { set(i,patched) }))
                    }
                }
            }
            else -> Unit
        }
    }
    return root
}

internal data class PluginRun(val stream: String?, val snapshot: Long, val process: Long)

internal fun SessionState.pluginRun(id: String) =
    PluginRun(streamId,snapshotGeneration,pluginGenerations[id] ?: 0L)

// 代次在 Reducer 内推进，避免界面合并连续的停止和启动通知后漏掉重启。
internal fun SessionState.withPlugins(next: List<PluginSummary>): SessionState {
    val byId = next.associateBy { it.id }
    val changed = plugins.filter { old ->
        val new = byId[old.id]
        new == null || new.state != old.state || new.enabled != old.enabled
    }.mapTo(mutableSetOf()) { it.id }
    if (changed.isEmpty()) return copy(plugins = next)
    return copy(
        plugins = next,
        pluginGenerations = pluginGenerations + changed.associateWith { (pluginGenerations[it] ?: 0L) + 1 },
        pluginViews = pluginViews.filterKeys { it.id !in changed },
    )
}

internal fun SessionState.pluginEvent(type: String, e: PluginEvent): SessionState {
    val slot = PluginSlot(e.id,e.slot)
    return when (type) {
        "plugins.changed" -> withPlugins(plugins.filterNot { it.id == e.id } +
            listOfNotNull(e.plugin?.takeUnless { e.change == "removed" }))
        "plugins.view_updated" -> copy(pluginViews = pluginViews + (slot to (e.root ?: return this)))
        "plugins.view_patched" -> {
            val root = pluginViews[slot] ?: return this
            copy(pluginViews = pluginViews + (slot to patchUiNodeByKey(root,e.key,e.node ?: return this)))
        }
        "plugins.surface_event" -> copy(pendingSurfaces = pendingSurfaces + e)
        else -> this
    }
}

internal class PluginEditors {
    private val documents = mutableMapOf<Pair<String,String>,PluginDocument>()

    private val runs = mutableMapOf<String,PluginRun>()

    fun bind(id: String, run: PluginRun) {
        if (runs.put(id,run) != run) documents.keys.removeAll { it.first == id }
    }

    fun collectInputs(
        id: String,
        keys: List<String>,
        drafts: Map<String,PluginDraft>,
        mounted: Map<String,PluginDocument>,
    ) = buildJsonObject {
        keys.forEach { key ->
            val field = drafts[key]?.field ?: mounted[key]?.field ?: documents[id to key]?.field
            field?.let { put(key,it.text) }
        }
    }

    fun findDocument(id: String, key: String) = documents[id to key]

    fun document(id: String, spec: JsonObject): PluginDocument {
        val key = spec.str("key",spec.str("path"))
        return documents.getOrPut(id to key) { PluginDocument(spec) }
    }
}

internal class PluginDocument(initial: JsonObject) {
    var spec by mutableStateOf(initial)
        private set
    var field by mutableStateOf(TextFieldValue(initial.str("modified")))
        private set
    var editing by mutableStateOf(false)
    private var baseline = initial.str("modified")
    private var position = 1 to 1
    val dirty get() = field.text != baseline

    fun payload() = (spec.obj("payload") ?: JsonObject(emptyMap())).merge {
        put("path",spec.str("path"))
        put("revision",spec["revision"] ?: JsonNull)
    }

    fun command(action: String, send: (String, JsonElement?) -> Unit) {
        if (spec.flag("read_only") || !dirty) return
        when (action) {
            "save" -> spec.str("save_action_id").takeIf { it.isNotBlank() }?.let { id ->
                send(id, payload().merge { put("content", field.text) })
            }
            "discard" -> edit(TextFieldValue(baseline))?.let {
                send(spec.str("change_action_id"), it)
            }
        }
    }

    private fun change(): JsonObject? {
        if (spec.str("change_action_id").isBlank()) return null
        return payload().merge {
            put("dirty", dirty)
            put("line", position.first)
            put("column", position.second)
        }
    }

    fun edit(next: TextFieldValue): JsonObject? {
        val previous = field
        field = next
        // Compose 的活动端是 selection.end，偏移量按 UTF-16 计。仅锚点或输入法组合区变化时不回报。
        val cursor = next.selection.end
        if (previous.selection.end == cursor && previous.text == next.text) return null
        var line = 1
        var lineStart = 0
        for (i in 0 until cursor) {
            if (next.text[i] == '\n') {
                line++
                lineStart = i + 1
            }
        }
        val current = line to (next.text.codePointCount(lineStart, cursor) + 1)
        if (position == current && (previous.text != baseline) == dirty) return null
        position = current
        return change()
    }

    // 保留原文档及动作上下文，旧槽位的布局仍由调用方从声明读取。
    fun sync(next: JsonObject): JsonObject? {
        if (spec == next) return null
        val previous = spec.str("revision").toULongOrNull()
        val revision = next.str("revision").toULongOrNull()
        if (previous != null && revision != null && revision < previous) return null
        val samePath = next.str("path") == spec.str("path")
        val ack = samePath && next.str("sync_mode") == "save_ack" &&
            revision != null && revision != previous
        spec = next
        if (samePath && previous == revision) return null
        baseline = next.str("modified")
        if (ack) return change()
        field = TextFieldValue(baseline)
        position = 1 to 1
        editing = false
        return if (samePath && next.str("sync_mode") == "reset") change() else null
    }
}

internal fun JsonObject.keyCaption() = str("keys")
internal fun JsonObject.activeTab(item: JsonObject) = str("active_id").isNotBlank() && str("active_id") == item.str("id")
internal fun JsonObject.tabPayload() = (obj("payload") ?: JsonObject(emptyMap())).merge { put("id",str("id")) }

internal class PluginDrag(val slot: PluginSlot, private val source: JsonObject) {
    fun drop(targetSlot: PluginSlot, target: JsonObject): JsonObject? {
        if (slot != targetSlot || source.str("drag_type").isBlank() ||
            source.str("drag_type") != target.str("drop_accept") || target.str("drop_action_id").isBlank()) return null
        return buildJsonObject {
            put("drag",source.getValue("drag_payload"))
            put("drop",target["drop_payload"] ?: JsonNull)
        }
    }
}
