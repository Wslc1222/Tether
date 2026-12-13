@file:OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class, androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
package xyz.tether.mobile

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.*
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*
import kotlinx.serialization.json.*

import androidx.compose.animation.core.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.style.TextOverflow

internal fun pluginGlyph(name: String?) = when(name) {
    "gauge","activity" -> "◴"
    "file-diff","diff" -> "±"
    "messages-square","message-square" -> "☵"
    "list-checks","check","check-square" -> "✓"
    "plus","add" -> "＋"
    "trash","trash-2","delete" -> "⌫"
    "x","close" -> "×"
    "image" -> "▧"
    "refresh-cw","rotate-cw" -> "↻"
    "send","arrow-up" -> "↑"
    "settings","settings-2" -> "⚙"
    "play" -> "▶"
    "pause" -> "Ⅱ"
    "square","stop" -> "■"
    "edit","pencil" -> "✎"
    "copy" -> "▣"
    "chevron-down" -> "⌄"
    "chevron-right" -> "›"
    "panel-right","columns-2" -> "◨"
    "maximize-2" -> "⤢"
    "globe" -> "◎"
    "more-horizontal","ellipsis" -> "…"
    else -> "◇"
}

@Composable
internal fun tone(name: String) = with(TetherPalette) {
    when(name) {
        "success" -> statusOk
        "warning" -> statusWarn
        "danger","error" -> statusErr
        "brain" -> brainAccent
        "accent","primary","info" -> accent
        "muted","secondary" -> textSecondary
        else -> textBody
    }
}

internal class PluginUi(val host: MobilePlugins, val slot: PluginSlot, val run: PluginRun) {
    var drag by mutableStateOf<PluginDrag?>(null)
    val drafts = mutableMapOf<String,PluginDraft>()
    val mountedInputs = mutableSetOf<String>()
    val mountedEditors = mutableMapOf<String,PluginDocument>()
    val sourceLocks = mutableMapOf<String,kotlinx.coroutines.sync.Mutex>()
    val anchors = mutableMapOf<String,androidx.compose.foundation.lazy.LazyListState>()
    val sources = mutableStateMapOf<String,List<SessionEvent>>()
    fun send(action: String, payload: JsonElement? = null) = host.dispatch(slot.id,action,payload,slot.slot)
    fun fire(n: JsonObject, prefix: String = "") = send(n.str(prefix+"action_id"),n[prefix+"payload"])
}

private fun spacing(s: String) = when(s) {
    "xs" -> 3
    "sm" -> 6
    "md" -> 10
    "lg" -> 14
    "xl" -> 18
    else -> s.toIntOrNull() ?: 0
}.dp

@Composable
internal fun PluginUi.Nodes(nodes: List<JsonObject>) {
    nodes.forEachIndexed { i,n -> key(n.str("key",i.toString())) { Node(n) } }
}

@Composable
internal fun PluginUi.Node(n: JsonObject, modifier: Modifier = Modifier) {
    if (!n.flag("visible",true)) return
    val kind = n.str("kind")
    val palette = TetherPalette
    val color = tone(n.str("tone"))
    val label = n.str("label")
    val value = n.str("value")
    val children = n.nodes("children")
    val gap = Arrangement.spacedBy(spacing(n.str("gap","sm")))
    val icon = n.str("icon").takeIf { it.isNotBlank() }?.let(::pluginGlyph).orEmpty()
    var m = modifier
    if (n.flag("full_width")) m = m.fillMaxWidth()
    if (n.num("max_width") > 0) m = m.widthIn(max = n.num("max_width").dp)
    if (n.num("width") > 0) m = m.width(n.num("width").dp)
    if (n.num("height") > 0) m = m.height(n.num("height").dp)
    if (n.num("max_height") > 0) m = m.heightIn(max = n.num("max_height").dp)
    if (n.flag("pulse")) {
        val alpha by rememberInfiniteTransition().animateFloat(.42f,1f,infiniteRepeatable(tween(750),RepeatMode.Reverse))
        m = m.alpha(alpha)
    }
    val container = kind == "box" || kind == "card"
    val drop = if (container) drag?.drop(slot,n) else null
    if (drop != null) {
        m = m.border(2.dp,palette.accent,RoundedCornerShape(10.dp)).clickable {
            drag = null
            send(n.str("drop_action_id"),drop)
        }
    } else if (container && n.str("drag_type").isNotBlank() && "drag_payload" in n) {
        m = m.combinedClickable(onClick = { fire(n) },onLongClick = { drag = PluginDrag(slot,n) })
    } else if (n.str("action_id").isNotEmpty() && (kind == "badge" || container || kind == "link"))
        m = m.clickable { fire(n) }
    Box(m) {
        when(kind) {
            "box","card","section","column","row","collapsible","scroll" -> {
                var open by remember(n.str("key")) { mutableStateOf(n.flag("default_open")) }
                val padding = n.str("padding",if (kind in listOf("card","section")) "md" else "")
                val shape = RoundedCornerShape(spacing(n.str("radius","md")))
                var frame: Modifier = Modifier.clip(shape)
                if (n.str("surface") !in listOf("","none","transparent") || kind == "card")
                    frame = frame.background(if (n.str("surface") == "lane") palette.sidebarBg else palette.insetBg)
                if (n.flag("border")) frame = frame.border(1.dp,palette.hairline,shape)
                if (n.flag("accent_bar")) frame = frame.drawBehind { drawRect(color,size = size.copy(width = 3.dp.toPx())) }
                frame = frame.padding(spacing(n.str("padding_x",padding)),spacing(n.str("padding_y",padding)))
                val row = kind == "row" || n.str("direction") in listOf("row","horizontal")
                if (kind == "scroll") {
                    val state = rememberScrollState()
                    if (n.flag("stick_to_bottom")) {
                        var follow by remember { mutableStateOf(true) }
                        LaunchedEffect(state.value) { if (state.isScrollInProgress) follow = state.maxValue - state.value < 64 }
                        LaunchedEffect(state.maxValue) { if (follow) state.scrollTo(state.maxValue) }
                    }
                    frame = if (row) frame.widthIn(max = LocalConfiguration.current.screenWidthDp.dp).horizontalScroll(state)
                        else frame.heightIn(max = LocalConfiguration.current.screenHeightDp.dp).verticalScroll(state)
                }
                val narrow = LocalConfiguration.current.screenWidthDp < 600
                val stacked = row && narrow && children.any { it.str("orientation") == "vertical" } &&
                    children.any { it.num("width") >= 180 }
                if (row && narrow && children.count { it.str("kind") == "button" } >= 4)
                    frame = frame.widthIn(max = LocalConfiguration.current.screenWidthDp.dp).horizontalScroll(rememberScrollState())
                if (stacked) Column(frame,verticalArrangement = gap) {
                    children.forEach { child ->
                        when {
                            child.str("orientation") == "vertical" -> HorizontalDivider()
                            child.flag("grow") -> Node(child,Modifier.weight(1f))
                            else -> Node(child,Modifier.fillMaxWidth().heightIn(max = 166.dp))
                        }
                    }
                }
                else if (row && n.flag("wrap")) FlowRow(frame,horizontalArrangement = gap) { Nodes(children) }
                else if (row) Row(frame, horizontalArrangement = if (n.str("justify") == "between") Arrangement.SpaceBetween else gap,
                    verticalAlignment = Alignment.CenterVertically) {
                    children.forEachIndexed { i,c -> key(c.str("key",i.toString())) {
                        Node(c,if (c.flag("grow") || c.str("size") == "flex") Modifier.weight(1f) else Modifier)
                    } }
                } else Column(frame, verticalArrangement = gap,
                    horizontalAlignment = if (n.str("align") == "center") Alignment.CenterHorizontally else Alignment.Start) {
                    if (kind == "collapsible") TextButton({ open = !open }) { Text((if (open) "▾ " else "▸ ") + icon + n.str("title")+" "+n.str("badge")) }
                    else if (n.str("title").isNotEmpty()) Text(icon+n.str("title")+" "+n.str("badge"),style = MaterialTheme.typography.titleMedium)
                    if (n.str("subtitle").isNotEmpty()) Text(n.str("subtitle"),color = palette.textSecondary)
                    if (kind != "collapsible" || open) children.forEachIndexed { i,c -> key(c.str("key",i.toString())) {
                        val grow = c.flag("grow",c.str("kind") in listOf("chat_timeline","diff_editor")) || c.str("size") == "flex"
                        Node(c,if (grow) Modifier.weight(1f) else Modifier)
                    } }
                }
            }
            "grid" -> {
                val count = n.num("columns",1).coerceAtLeast(1)
                if (count > 2) Row(Modifier.widthIn(max = LocalConfiguration.current.screenWidthDp.dp).horizontalScroll(rememberScrollState()),horizontalArrangement = gap) {
                    children.forEach { Node(it,Modifier.width(280.dp)) }
                } else Column(verticalArrangement = gap) {
                    children.chunked(count).forEach { group -> Row(horizontalArrangement = gap) {
                        group.forEach { Node(it,Modifier.weight(1f)) }
                    } }
                }
            }
            "list","key_value" -> Column {
                n.nodes("items").forEach { item ->
                    Row(Modifier.fillMaxWidth().background(if (item.flag("selected")) palette.accentSoft else Color.Transparent)
                        .clickable(item.containsKey("action_id")) { fire(item) }.padding(8.dp)) {
                        Column(Modifier.weight(1f)) {
                            Text(item.str("title",item.str("key")))
                            item["subtitle"]?.let { Text(item.str("subtitle"),style = MaterialTheme.typography.bodySmall) }
                        }
                        Text(item.str("badge",item.str("value")),color = tone(item.str("tone")))
                    }
                }
            }
            "tabs","tab_strip" -> {
                val tabs = n.nodes(if (kind == "tabs") "tabs" else "items")
                var selected by remember(n.str("active_tab")) { mutableStateOf(n.str("active_tab",tabs.firstOrNull()?.str("id").orEmpty())) }
                Column(Modifier.widthIn(max = LocalConfiguration.current.screenWidthDp.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Row(Modifier.weight(1f).horizontalScroll(rememberScrollState())) {
                            tabs.forEach { t ->
                                val id = t.str("id")
                                val active = if (kind == "tabs") id == selected else n.activeTab(t)
                                val payload = t.tabPayload()
                                Row(Modifier.background(if (active) palette.accentSoft else Color.Transparent)
                                    .combinedClickable(onClick = {
                                        if (kind == "tabs") selected = id else if (!active) send(n.str("select_action_id"),payload)
                                    },onDoubleClick = {
                                        send(n.str(if (active) "rename_action_id" else "select_action_id"),payload)
                                    }).padding(10.dp),verticalAlignment = Alignment.CenterVertically) {
                                    if (t.containsKey("dot_tone")) Node(buildJsonObject {
                                        put("kind","dot"); put("tone",t.str("dot_tone")); put("pulse",t.flag("dot_pulse"))
                                    })
                                    Text(t.str("label"),Modifier.widthIn(max = n.num("tab_max_width",200).dp),maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    Text(t.str("badge"),color = tone(t.str("badge_tone","danger")))
                                    if (t.flag("closable") && n.containsKey("close_action_id"))
                                        Text(" × ",Modifier.clickable { send(n.str("close_action_id"),payload) })
                                }
                            }
                        }
                        if (n.containsKey("add_action_id")) TextButton({ fire(n,"add_") }) { Text("＋") }
                    }
                    Nodes(tabs.find { it.str("id") == selected }?.nodes("children").orEmpty())
                }
            }
            "divider" -> if (n.str("orientation") == "vertical") VerticalDivider() else HorizontalDivider()
            "spacer" -> Spacer(Modifier.size(spacing(n.str("size","sm"))))
            "text" -> Text(value,color = color,maxLines = n.num("max_lines",if (n.flag("truncate")) 1 else Int.MAX_VALUE).coerceAtLeast(1),
                overflow = TextOverflow.Ellipsis,style = when(n.str("style")) {
                    "title" -> MaterialTheme.typography.titleMedium
                    "caption","label" -> MaterialTheme.typography.labelMedium
                    else -> MaterialTheme.typography.bodyMedium
                })
            "badge","kbd" -> Text(icon + (if (n.flag("dot")) "● " else "") + if (kind == "kbd") n.keyCaption() else label,
                Modifier.background(color.copy(alpha=.12f),RoundedCornerShape(6.dp)).padding(5.dp,2.dp),color = color,style = MaterialTheme.typography.labelSmall)
            "dot" -> Box(Modifier.size(n.num("size",8).dp).background(color, RoundedCornerShape(50)))
            "avatar" -> Box(Modifier.offset(x = if (n.flag("overlap")) (-8).dp else 0.dp).size(n.num("size",32).dp)
                .background(color.copy(alpha=.18f),RoundedCornerShape(50)),contentAlignment = Alignment.Center) { Text(n.str("name").take(1),color = color) }
            "icon" -> Text(pluginGlyph(n.str("name")),color = color)
            "alert","empty_state","stat" -> Column(Modifier.padding(8.dp)) {
                Text(n.str("title",label),style = MaterialTheme.typography.titleMedium)
                Text(n.str("message",n.str("description",value+n.str("unit"))),color = color)
                if (n.containsKey("hint")) Text(n.str("hint"),style = MaterialTheme.typography.bodySmall)
            }
            "spinner" -> Row { CircularProgressIndicator(Modifier.size(20.dp)); Text(label) }
            "skeleton" -> Column { repeat(n.num("lines",1)) { Box(Modifier.padding(3.dp).fillMaxWidth().height(14.dp).background(palette.insetBg)) } }
            "link" -> {
                val uri = LocalUriHandler.current
                Text(label,Modifier.clickable(!n.containsKey("action_id")) { runCatching { uri.openUri(n.str("url")) } },color = palette.markdownLink)
            }
            "progress" -> Column(horizontalAlignment = Alignment.CenterHorizontally) {
                val fraction = (value.toFloatOrNull() ?: 0f).coerceIn(0f,1f)
                Text(label,style = MaterialTheme.typography.labelMedium)
                val ringColor = n.str("color").removePrefix("#").takeIf { it.length == 6 }?.toLongOrNull(16)
                    ?.let { Color(0xff000000L or it) } ?: color
                if (n.str("variant") == "circle") Box(contentAlignment = Alignment.Center) {
                    Canvas(Modifier.size(n.num("size",60).dp).padding(4.dp)) {
                        val ring = Stroke(width = 4.dp.toPx())
                        drawArc(palette.hairline,0f,360f,false,style = ring)
                        drawArc(ringColor,-90f,360f*fraction,false,style = ring)
                    }
                    Text(n.str("value_label","${(fraction*100).toInt()}%"),style = MaterialTheme.typography.labelSmall)
                } else {
                    Text(n.str("value_label"))
                    LinearProgressIndicator({ fraction },Modifier.fillMaxWidth(),color)
                }
                if (n.containsKey("caption")) Text(n.str("caption"))
            }
            "markdown" -> MarkdownText(n.str("content"))
            "image" -> PluginImage(n)
            "code","table","log_list" -> Column(Modifier.widthIn(max = LocalConfiguration.current.screenWidthDp.dp).horizontalScroll(rememberScrollState())) {
                if (kind == "table") (listOf(n.arr("columns")) + n.arr("rows").filterIsInstance<JsonArray>()).forEach { cells ->
                    Row { cells.forEach { Text(it.jsonPrimitive.content,Modifier.width(132.dp).padding(4.dp)) } }
                } else Text(if (kind == "code") n.str("content") else n.arr("entries").joinToString("\n") { it.jsonPrimitive.content },fontFamily = FontFamily.Monospace)
            }
            "button" -> PluginButton(n)
            "input","textarea" -> Editor(n)
            "checkbox","switch" -> Row(verticalAlignment = Alignment.CenterVertically) {
                val change = { checked: Boolean -> send(n.str("action_id"),(n.obj("payload") ?: JsonObject(emptyMap())).merge { put("checked",checked) }) }
                if (kind == "checkbox") Checkbox(n.flag("checked"),change,enabled = !n.flag("disabled"))
                else Switch(n.flag("checked"),change)
                Text(label)
            }
            "select","segmented" -> {
                val options = n.nodes("options")
                val choose = { v: String -> send(n.str("action_id"),buildJsonObject { put("value",v) }) }
                if (kind == "segmented") FlowRow {
                    options.forEach { o -> FilterChip(o.str("value") == n.str("selected"),{ choose(o.str("value")) },{ Text(o.str("label")) }) }
                } else Choice(n.str("selected"),options.associate { it.str("value") to it.str("label") },n.str("placeholder","选择"),choose = choose)
            }
            "model_picker" -> ModelPicker(n)
            "chat_timeline" -> Timeline(n)
            "chat_message" -> Message(n)
            "chat_composer" -> Composer(n)
            "diff_editor" -> DiffEditor(n)
            else -> Text("暂不支持的组件 · $kind",color = palette.textSecondary)
        }
    }
}

@Composable
internal fun Choice(value: String, options: Map<String,String>, placeholder: String, enabled: Boolean = true, choose: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        TextButton({ open = true },enabled = enabled) { Text((options[value] ?: value.ifBlank { placeholder })+" ▾") }
        DropdownMenu(open,{ open = false }) {
            options.forEach { (id,label) -> DropdownMenuItem({ Text(label) },{ open = false; choose(id) }) }
        }
    }
}

@Composable
private fun PluginUi.ModelPicker(n: JsonObject) {
    val runners = host.endpoint.state.collectAsState().value.sessionState.runners
    val runner = runners.find { it.id == n.str("runner_id") } ?: runners.firstOrNull { it.available } ?: return
    val model = n.str("model")
    val level = n.str("thinking_level")
    val tier = n.str("service_tier")
    fun update(r: String, m: String = "", l: String = "", t: String = "") {
        send(n.str("action_id"),(n.obj("payload") ?: JsonObject(emptyMap())).merge {
            put("runner_id",r); put("model",m.ifEmpty { null })
            put("thinking_level",l.ifEmpty { null }); put("service_tier",t.ifEmpty { null })
        })
    }
    if (n.flag("disabled")) { Text(model.ifEmpty { runner.displayName }); return }
    val defaults = if (n.flag("allow_default")) mapOf("" to "默认") else emptyMap()
    FlowRow {
        if (n.flag("allow_runner_switch",true))
            Choice(runner.id,runners.associate { it.id to it.displayName },"执行器") { update(it) }
        Choice(model,defaults + (runner.detectedModels + listOfNotNull(runner.defaultModel)).associateWith { it },n.str("placeholder","模型")) { update(runner.id,it) }
        val levels = runner.thinkingLevelsFor(model.ifBlank { null })
        if (levels.isNotEmpty()) Choice(level,defaults + levels.associateWith { it },"思考") { update(runner.id,model,it,tier) }
        val tiers = runner.modelServiceTiers[model.ifBlank { runner.defaultModel }] ?: runner.serviceTiers
        if (tiers.isNotEmpty()) Choice(tier,defaults + tiers.associate { it.id to it.label },"速度") { update(runner.id,model,level,it) }
    }
}
