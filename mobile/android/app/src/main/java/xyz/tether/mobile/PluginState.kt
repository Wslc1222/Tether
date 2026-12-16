package xyz.tether.mobile

import androidx.compose.runtime.*
import androidx.compose.ui.text.input.TextFieldValue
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

    fun drawerEntry(plugin: PluginSummary): PluginDrawerEntry? {
        if (!plugin.enabled) return null
        if (plugin.rail != null || plugin.target == "main_view" || plugin.headers.isEmpty()) {
            return plugin.target?.let { PluginDrawerEntry(plugin) }
        }
        return headers(plugin).firstOrNull()?.let { PluginDrawerEntry(plugin, it) }
    }
}

data class PluginSlot(val id: String, val slot: String)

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
    data object Settings : PluginDestination
}

internal fun PluginEvent.destination(): PluginDestination? {
    if (kind != "navigate") return null
    val view = params.str("view")
    val id = view.removePrefix("plugin:").takeIf { view.startsWith("plugin:") && it.isNotBlank() }
        ?: params.str("plugin_id").takeIf { it.isNotBlank() }
    return when {
        view == "command" -> PluginDestination.Command(params.str("session_id").takeIf { it.isNotBlank() })
        view == "settings" -> PluginDestination.Settings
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
