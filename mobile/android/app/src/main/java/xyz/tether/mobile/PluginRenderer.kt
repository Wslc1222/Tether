@file:OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class, androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
package xyz.tether.mobile

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.graphicsLayer
import android.widget.Toast
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.*
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*
import kotlinx.serialization.json.*

import androidx.compose.animation.core.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.style.TextOverflow

import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.selected
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable

@Composable
internal fun tone(name: String) = with(TetherPalette) {
    when(name) {
        "success" -> statusOk
        "warning" -> statusWarn
        "danger","error" -> errorText
        "bot", "brain" -> botAccent
        "accent" -> accent
        "primary" -> button
        "info" -> info
        "muted","secondary" -> textSecondary
        else -> textBody
    }
}

internal class PluginUi(val host: MobilePlugins, val slot: PluginSlot, val run: PluginRun) {
    var attempt by mutableIntStateOf(0)
    var failure by mutableStateOf<String?>(null)
    var drag by mutableStateOf<PluginDrag?>(null)
    val drafts = mutableMapOf<String,PluginDraft>()
    val mountedInputs = mutableSetOf<String>()
    val mountedEditors = mutableMapOf<String,PluginDocument>()
    val sourceLocks = mutableMapOf<String,kotlinx.coroutines.sync.Mutex>()
    val directory = TimelineDirectory()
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

// 分栏优先取自身实测宽度。横向滚动轴可能无界，此时沿用最近一层的有限视口。
internal fun pluginViewportWidth(slot: Dp, measured: Dp = Dp.Unspecified): Dp = when {
    measured.value.isFinite() -> measured
    slot.value.isFinite() -> slot
    else -> 320.dp
}

@Composable
private fun MeasuredPluginViewport(modifier: Modifier = Modifier, content: @Composable (Dp) -> Unit) {
    BoxWithConstraints(modifier, propagateMinConstraints = true) {
        val width = pluginViewportWidth(LocalSlotMaxWidth.current, maxWidth)
        CompositionLocalProvider(LocalSlotMaxWidth provides width) { content(width) }
    }
}

// 不换行的窄工具栏需要保留所有操作。滚动轴上没有可分配的剩余宽度，标题改用有限上界。
internal fun scrollingToolbarGrowLimit(
    viewportWidth: Dp,
    kind: String,
    wrap: Boolean,
    children: List<JsonObject>,
): Dp? {
    if (wrap || kind == "scroll" || viewportWidth >= 600.dp || children.count { it.str("kind") == "button" } < 3) return null
    return minOf(200.dp, viewportWidth * 0.5f)
}

// 横向 scroll 会给子节点无限宽度，内层滚动视口必须先恢复有限约束。
@Composable
internal fun Modifier.pluginHorizontalScroll(state: ScrollState = rememberScrollState()): Modifier =
    widthIn(max = pluginViewportWidth(LocalSlotMaxWidth.current)).horizontalScroll(state)

internal val JsonObject.isPluginCard: Boolean
    get() = str("kind") == "card" || str("surface") == "surface" && str("direction") != "row"

private fun JsonObject.containerShape(): RoundedCornerShape {
    obj("node_style")?.number("radius")?.let { return RoundedCornerShape(it.dp) }
    val radius = str("radius", if (isPluginCard || str("surface") == "lane") "xl" else "md")
    return if (radius == "full") RoundedCornerShape(50) else RoundedCornerShape(spacing(radius))
}

internal fun Modifier.pluginClip(shape: Shape, overflow: String?) =
    if (overflow == "visible") this else clip(shape)

internal fun Modifier.pluginOpacity(value: Float, overflow: String?) =
    // Modifier.alpha 在半透明时会裁剪到图层边界，外伸的角标和文字也应随节点淡出。
    if (overflow == "visible") graphicsLayer(alpha = value, clip = false,
        compositingStrategy = CompositingStrategy.ModulateAlpha)
    else alpha(value)

internal val LocalPluginBottomOverlayInset = compositionLocalOf { 0.dp }

internal fun pluginSlotDockInset(slotName: String, dockInset: Dp): Dp =
    if (slotName == "main_header") 0.dp else dockInset

internal fun JsonObject.hasFloatingChatLayout(): Boolean {
    if (!flag("visible", true)) return false
    val kind = str("kind")
    if (kind != "column" && kind != "box") return false
    if (str("direction") in listOf("row", "horizontal")) return false
    val children = nodes("children").filter { it.flag("visible", true) && it.str("kind") != "context_actions" }
    return children.any { it.str("kind") == "chat_timeline" } &&
        children.any { it.str("kind") == "chat_composer" }
}

internal val JsonObject.pluginBorder: Boolean
    get() = flag("border", isPluginCard || str("surface") == "lane")

@Composable
internal fun PluginUi.Nodes(nodes: List<JsonObject>) {
    nodes.forEachIndexed { i,n -> key(n.str("key",i.toString())) { Node(n) } }
}

// 坐标是物理左上角相对容器的逻辑距离。两端都指定、尺寸省略时拉伸该轴。
internal data class PluginAxis(val start: Int?, val end: Int?, val extent: Int?, val parent: Int) {
    val fixed = extent ?: if (start != null && end != null) (parent - start - end).coerceAtLeast(0) else null
    fun offset(measured: Int) = start ?: if (end != null) parent - end - measured else 0
}

@Composable
private fun PluginUi.PluginLayers(
    children: List<JsonObject>, hasLayers: Boolean,
    content: @Composable (List<JsonObject>) -> Unit,
) {
    if (!hasLayers) {
        content(children)
        return
    }
    val (layers, flow) = children.partition { it.obj("node_style")?.str("position") == "absolute" }
    // 先测量正常流，再按声明顺序叠放绝对定位的子节点。连线和点击区不占用行列间距。
    Layout(content = {
        Box(propagateMinConstraints = true) { content(flow) }
        Nodes(layers)
    }) { measurables, constraints ->
        val base = measurables.first().measure(constraints)
        val overlays = layers.mapIndexed { index, node ->
            val style = node.getValue("node_style").jsonObject
            fun px(field: String) = style.number(field)?.dp?.roundToPx()
            val x = PluginAxis(px("left"), px("right"), px("width"), base.width)
            val y = PluginAxis(px("top"), px("bottom"), px("height"), base.height)
            val child = measurables[index + 1].measure(Constraints(
                minWidth = x.fixed ?: 0, maxWidth = x.fixed ?: base.width,
                minHeight = y.fixed ?: 0, maxHeight = y.fixed ?: base.height,
            ))
            Triple(child, x.offset(child.width), y.offset(child.height))
        }
        layout(base.width, base.height) {
            base.place(0, 0)
            overlays.forEach { (child, x, y) -> child.place(x, y) }
        }
    }
}

@Composable
internal fun PluginUi.Node(n: JsonObject, modifier: Modifier = Modifier) {
    if (!n.flag("visible",true)) return
    val kind = n.str("kind")
    val palette = TetherPalette
    val color = tone(n.str("tone"))
    val label = n.str("label")
    val value = n.str("value")
    val children = n.nodes("children").filter { it.flag("visible", true) && it.str("kind") != "context_actions" }
    val icon = n.str("icon")
    val card = n.isPluginCard
    val style = n.obj("node_style")
    val overflow = style?.str("overflow")
    val positioned = style?.str("position") == "absolute"
    val hasLayers = children.any { it.obj("node_style")?.str("position") == "absolute" }
    val fixedBounds = kind == "vector" || positioned || hasLayers
    val width = style?.number("width") ?: if (fixedBounds) n.number("width") else null
    val height = style?.number("height") ?: if (fixedBounds) n.number("height") else null
    var m = modifier
    style?.number("opacity")?.let { m = m.pluginOpacity(it, overflow) }
    // 当容器比屏幕宽时保留整张画布的逻辑宽度，避免只压缩矢量层导致连线与点击区错位。
    if (hasLayers && width != null && overflow.isNullOrEmpty()) {
        m = m.pluginHorizontalScroll()
    }
    if (width != null) m = m.width(width.dp)
    else if (n.flag("full_width")) m = m.fillMaxWidth()
    if (overflow == "hidden") m = m.clipToBounds()
    if (height != null) m = m.height(height.dp)
    if (n.num("max_width") > 0) m = m.widthIn(max = n.num("max_width").dp)
    if (width == null && n.num("width") > 0) {
        // 桌面工具组的固定宽度可能放不下移动端的触控区。
        val buttonWidth = (children.count { it.str("kind") == "button" } * 56 - 8).coerceAtLeast(0)
        m = m.width(maxOf(n.num("width"), buttonWidth).dp)
    }
    if (height == null && !card && n.num("height") > 0) m = m.heightIn(min = n.num("height").dp)
    if (n.num("max_height") > 0) m = m.heightIn(max = n.num("max_height").dp)
    if (n.flag("pulse")) {
        val alpha by rememberInfiniteTransition().animateFloat(.42f,1f,infiniteRepeatable(tween(750),RepeatMode.Reverse))
        m = m.pluginOpacity(alpha, overflow)
    }
    val container = kind == "box" || kind == "card"
    val actionRow = n.str("action_id").isNotBlank() &&
        (kind == "row" || container && n.str("direction") in listOf("row", "horizontal"))
    val tooltip = n.str("tooltip")
    if (tooltip.isNotBlank() && n.str("action_id").isNotBlank()) {
        m = m.semantics { contentDescription = tooltip }
    }
    val drop = if (container) drag?.drop(slot,n) else null
    val draggable = container && n.str("drag_type").isNotBlank() && "drag_payload" in n
    val clickable = actionRow || n.str("action_id").isNotEmpty() && (kind == "badge" || container || kind == "link")
    var feedback: Modifier? = null
    if (drop != null || draggable || clickable) {
        val shape = if (kind == "badge" || kind == "link") RoundedCornerShape(6.dp) else n.containerShape()
        m = m.pluginClip(shape, overflow)
        // 允许外伸时，只有独立的点击反馈层需要圆角遮罩，子节点与命中区域互不影响。
        val source = if (overflow == "visible") remember { MutableInteractionSource() } else null
        val indication = if (source == null) LocalIndication.current else null
        if (source != null) feedback = Modifier.clip(shape).indication(source, LocalIndication.current)
        m = when {
            drop != null -> m.border(2.dp, palette.button, shape).clickable(source, indication) {
                drag = null
                send(n.str("drop_action_id"), drop)
            }
            draggable -> m.combinedClickable(source, indication, onClick = { fire(n) },
                onLongClick = { drag = PluginDrag(slot, n) })
            tooltip.isBlank() -> m.clickable(source, indication, role = Role.Button) { fire(n) }
            else -> {
                val context = LocalContext.current
                m.combinedClickable(source, indication, role = Role.Button, onClick = { fire(n) },
                    onLongClickLabel = "查看提示", onLongClick = { Toast.makeText(context, tooltip, Toast.LENGTH_LONG).show() })
            }
        }
    }
    if (actionRow && !positioned && height == null) m = m.heightIn(min = if (slot.slot == "main_header") 34.dp else 42.dp)
    Box(m, contentAlignment = if (actionRow) Alignment.CenterStart else Alignment.TopStart,
        propagateMinConstraints = fixedBounds || width != null || height != null) {
        when(kind) {
            "box","card","section","column","row","collapsible","scroll" -> PluginLayers(children, hasLayers) {
                Container(n, it, card, color)
            }
            "grid" -> PluginLayers(children, hasLayers) { flow ->
                val count = n.num("columns",1).coerceAtLeast(1)
                val gap = Arrangement.spacedBy(maxOf(8.dp, spacing(n.str("gap","sm"))))
                if (count > 2 && !flow.all { it.str("kind") == "progress" }) {
                    Row(Modifier.pluginHorizontalScroll(), horizontalArrangement = gap) {
                        flow.forEach { Node(it, Modifier.width(280.dp)) }
                    }
                } else Column(Modifier.fillMaxWidth(), verticalArrangement = gap) {
                    flow.chunked(count).forEach { group ->
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = gap) {
                            group.forEach { Node(it, Modifier.weight(1f)) }
                            repeat(count - group.size) { Spacer(Modifier.weight(1f)) }
                        }
                    }
                }
            }
            "list","key_value" -> Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                n.nodes("items").forEach { item ->
                    val clickable = item.str("action_id").isNotBlank()
                    val selected = item.flag("selected")
                    val ink = if (selected) palette.accentFg else palette.textPrimary
                    Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp))
                        .background(if (selected) palette.button else Color.Transparent)
                        .then(if (clickable) Modifier.clickable(role = Role.Button) { fire(item) } else Modifier)
                        .heightIn(min = if (clickable) 42.dp else 32.dp)
                        .padding(horizontal = 8.dp, vertical = 5.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                        if (item.str("icon").isNotBlank()) PluginIcon(item.str("icon"), if (selected) ink else tone(item.str("tone","muted")), Modifier.size(16.dp))
                        Column(Modifier.weight(1f)) {
                            Text(item.str("title",item.str("key")), color = ink)
                            item["subtitle"]?.let { Text(item.str("subtitle"), color = ink, style = MaterialTheme.typography.bodySmall) }
                        }
                        Text(item.str("badge",item.str("value")), color = if (selected) ink else tone(item.str("tone")))
                    }
                }
            }
            "tabs","tab_strip" -> Tabs(n)
            "divider" -> if (n.str("orientation") == "vertical") VerticalDivider() else HorizontalDivider()
            "context_actions" -> Unit
            "spacer" -> Spacer(Modifier.size(spacing(n.str("size","sm"))))
            "text" -> Text(value, modifier = if (n.str("align") == "center") Modifier.fillMaxWidth() else Modifier,
                textAlign = if (n.str("align") == "center") TextAlign.Center else TextAlign.Start, color = color, maxLines = n.num("max_lines",if (n.flag("truncate")) 1 else Int.MAX_VALUE).coerceAtLeast(1),
                overflow = TextOverflow.Ellipsis,style = when(n.str("style")) {
                    "title" -> MaterialTheme.typography.titleMedium
                    "caption","label" -> MaterialTheme.typography.labelMedium
                    else -> MaterialTheme.typography.bodyMedium
                })
            "badge","kbd" -> Row(
                Modifier.background(palette.softBackground(color),RoundedCornerShape(6.dp)).padding(5.dp,2.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically,
            ) {
                if (icon.isNotBlank()) PluginIcon(icon, color, Modifier.size(13.dp))
                if (n.flag("dot")) StatusDot(color)
                val caption = if (kind == "kbd") n.keyCaption() else label
                if (caption.isNotBlank()) Text(caption, color = color, style = MaterialTheme.typography.labelSmall)
            }
            "dot" -> Box(Modifier.size(n.num("size",8).dp).background(color, RoundedCornerShape(50)))
            "vector" -> PluginVector(n)
            "avatar" -> PluginAvatar(n, n.str("name"), avatarSize(n.str("size"), slot.slot == "main_header"), color)
            "icon" -> PluginIcon(n.str("name"), color, Modifier.size(n.num("size",18).dp))
            "alert","empty_state","stat" -> Column(Modifier.padding(8.dp)) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (icon.isNotBlank()) PluginIcon(icon, color)
                    Text(n.str("title",label),style = MaterialTheme.typography.titleMedium)
                }
                Text(n.str("message",n.str("description",value+n.str("unit"))),color = color)
                if (n.containsKey("hint")) Text(n.str("hint"),style = MaterialTheme.typography.bodySmall)
            }
            "spinner" -> Row { CircularProgressIndicator(Modifier.size(20.dp)); Text(label) }
            "skeleton" -> Column { repeat(n.num("lines",1)) { Box(Modifier.padding(3.dp).fillMaxWidth().height(14.dp).background(palette.insetBg)) } }
            "link" -> {
                val uri = LocalUriHandler.current
                Text(label,Modifier.clip(RoundedCornerShape(6.dp)).clickable(!n.containsKey("action_id")) { runCatching { uri.openUri(n.str("url")) } },color = palette.markdownLink)
            }
            "progress" -> Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(8.dp)) {
                val fraction = (value.toFloatOrNull() ?: 0f).coerceIn(0f,1f)
                if (label.isNotBlank()) Text(label, style = MaterialTheme.typography.labelMedium,
                    color = palette.textPrimary, maxLines = 1, overflow = TextOverflow.Ellipsis)
                val ringColor = n.str("color").removePrefix("#").takeIf { it.length == 6 }?.toLongOrNull(16)
                    ?.let { Color(0xff000000L or it) } ?: color
                if (n.str("variant") == "circle") Box(contentAlignment = Alignment.Center) {
                    Canvas(Modifier.size(n.num("size",60).dp).padding(4.dp)) {
                        val ring = Stroke(width = 4.dp.toPx())
                        drawArc(palette.hairline,0f,360f,false,style = ring)
                        drawArc(ringColor,-90f,360f*fraction,false,style = ring)
                    }
                    Text(n.str("value_label","${(fraction*100).toInt()}%"), style = MaterialTheme.typography.labelMedium,
                        fontWeight = FontWeight.SemiBold, color = palette.textPrimary)
                } else {
                    if (n.str("value_label").isNotBlank()) Text(n.str("value_label"), style = MaterialTheme.typography.labelMedium)
                    LinearProgressIndicator({ fraction },Modifier.fillMaxWidth(),ringColor)
                }
                if (n.str("caption").isNotBlank()) Text(n.str("caption"), style = MaterialTheme.typography.labelSmall,
                    textAlign = TextAlign.Center, color = palette.textSecondary)
            }
            "markdown" -> MarkdownText(n.str("content"))
            "image" -> PluginImage(n)
            "code" -> CodeBlock(n.str("content"), n.str("language"),
                Modifier.widthIn(max = pluginViewportWidth(LocalSlotMaxWidth.current)))
            "table","log_list" -> Column(Modifier.pluginHorizontalScroll()) {
                if (kind == "table") (listOf(n.arr("columns")) + n.arr("rows").filterIsInstance<JsonArray>()).forEach { cells ->
                    Row { cells.forEach { Text(it.jsonPrimitive.content,Modifier.width(132.dp).padding(4.dp)) } }
                } else Text(n.arr("entries").joinToString("\n") { it.jsonPrimitive.content },fontFamily = FontFamily.Monospace)
            }
            "button" -> PluginButton(n)
            "input","textarea" -> Editor(n)
            "checkbox","switch" -> {
                val enabled = !n.flag("disabled")
                val checked = n.flag("checked")
                val role = if (kind == "checkbox") Role.Checkbox else Role.Switch
                Row(Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp).clip(MaterialTheme.shapes.medium).toggleable(checked, enabled, role) { value ->
                    send(n.str("action_id"), (n.obj("payload") ?: buildJsonObject {}).merge { put("checked", value) })
                }, horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (kind == "checkbox") Checkbox(checked, null, enabled = enabled)
                    else Switch(checked, null, enabled = enabled)
                    Text(label)
                }
            }
            "select","segmented" -> {
                val options = n.nodes("options")
                val choose = { v: String -> send(n.str("action_id"),buildJsonObject { put("value",v) }) }
                if (kind == "segmented") FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    options.forEach { o ->
                        val selected = o.str("value") == n.str("selected")
                        Box(Modifier.padding(vertical = 4.dp).clip(RoundedCornerShape(8.dp))
                            .background(if (selected) palette.button else palette.insetBg)
                            .selectable(selected, role = Role.Tab) { choose(o.str("value")) }
                            .sizeIn(minWidth = 36.dp, minHeight = 32.dp).padding(horizontal = 10.dp),
                            contentAlignment = Alignment.Center) {
                            Text(o.str("label"), color = if (selected) palette.accentFg else palette.textSecondary,
                                style = MaterialTheme.typography.labelMedium)
                        }
                    }
                } else Choice(n.str("selected"),options.associate { it.str("value") to it.str("label") },n.str("placeholder","选择"),choose = choose)
            }
            "model_picker" -> ModelPicker(n)
            "chat_timeline" -> Timeline(n)
            "chat_message" -> Message(n)
            "chat_composer" -> Composer(n)
            "diff_editor" -> MeasuredPluginViewport { width -> DiffEditor(n, width) }
            else -> Text("暂不支持的组件 · $kind",color = palette.textSecondary)
        }
        feedback?.let { Box(Modifier.matchParentSize().then(it)) }
    }
}

@Composable
internal fun Choice(value: String, options: Map<String,String>, placeholder: String, enabled: Boolean = true, choose: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        Row(Modifier.padding(vertical = 4.dp).clip(RoundedCornerShape(9.dp))
            .background(TetherPalette.insetBg)
            .clickable(enabled = enabled, role = Role.Button) { open = true }
            .sizeIn(minWidth = 40.dp, minHeight = 34.dp).padding(horizontal = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalAlignment = Alignment.CenterVertically) {
            val tint = if (enabled) TetherPalette.button else TetherPalette.textSecondary
            Text(options[value] ?: value.ifBlank { placeholder }, Modifier.weight(1f, fill = false),
                style = MaterialTheme.typography.labelMedium, color = tint, maxLines = 1, overflow = TextOverflow.Ellipsis)
            PluginIcon("chevron-down", tint, Modifier.size(14.dp))
        }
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
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (n.flag("allow_runner_switch",true))
            Choice(runner.id,runners.associate { it.id to it.displayName },"执行器") { update(it) }
        Choice(model,defaults + (runner.detectedModels + listOfNotNull(runner.defaultModel)).associateWith { it },n.str("placeholder","模型")) { update(runner.id,it) }
        val levels = runner.thinkingLevelsFor(model.ifBlank { null })
        if (levels.isNotEmpty()) Choice(level,defaults + levels.associateWith { it },"思考") { update(runner.id,model,it,tier) }
        val tiers = runner.modelServiceTiers[model.ifBlank { runner.defaultModel }] ?: runner.serviceTiers
        if (tiers.isNotEmpty()) Choice(tier,defaults + tiers.associate { it.id to it.label },"速度") { update(runner.id,model,level,it) }
    }
}

@Composable
private fun PluginUi.Container(n: JsonObject, children: List<JsonObject>, card: Boolean, color: Color) {
    val kind = n.str("kind")
    val palette = TetherPalette
    // reveal_on_hover 在触屏上保持容器和子操作常显。
    val row = kind == "row" || n.str("direction") in listOf("row","horizontal")
    val lane = n.str("surface") == "lane"
    val shape = n.containerShape()
    val style = n.obj("node_style")
    val surface = palette.pluginColor(style?.get("bg")) ?: when {
        lane -> palette.sidebarBg
        card || n.str("surface") == "surface" -> palette.surfaceBg
        n.str("surface") in listOf("", "none", "transparent") -> Color.Transparent
        else -> palette.insetBg
    }
    var frame: Modifier = if (card || lane) Modifier.fillMaxWidth() else Modifier
    val border = n.pluginBorder
    if (surface != Color.Transparent || border) {
        frame = frame.pluginClip(shape, style?.str("overflow")).background(surface, shape)
    }
    val borderWidth = style?.number("border_width")
    if (borderWidth != null && borderWidth > 0f) {
        frame = frame.border(borderWidth.dp, palette.pluginColor(style["border_color"]) ?: palette.hairline, shape)
    } else if (border && n.flag("border")) frame = frame.border(1.dp,palette.hairline,shape)
    else if (border) frame = frame.background(palette.insetBg.copy(.32f), shape)
    if (n.flag("accent_bar")) frame = frame.drawBehind { drawRect(color,size = size.copy(width = 3.dp.toPx())) }
    val header = slot.slot == "main_header"
    val compactHeader = header && pluginViewportWidth(LocalSlotMaxWidth.current) < 600.dp
    val padding = n.str("padding",if (kind in listOf("card","section")) "md" else "")
    val paddingX = when {
        compactHeader && children.any { it.str("kind") == "tab_strip" } -> 0.dp
        compactHeader -> minOf(4.dp, spacing(n.str("padding_x", padding)))
        else -> spacing(n.str("padding_x", padding))
    }
    frame = if (card) frame.padding(10.dp) else frame.padding(paddingX, spacing(n.str("padding_y",padding)))
    val config = LocalConfiguration.current
    if (kind == "scroll") {
        val state = rememberScrollState()
        if (n.flag("stick_to_bottom")) {
            var follow by remember { mutableStateOf(true) }
            LaunchedEffect(state.value) { if (state.isScrollInProgress) follow = state.maxValue - state.value < 64 }
            LaunchedEffect(state.maxValue) { if (follow) state.scrollTo(state.maxValue) }
        }
        frame = if (row) frame.pluginHorizontalScroll(state)
            else frame.heightIn(max = config.screenHeightDp.dp).verticalScroll(state)
    }
    val spacing = when {
        compactHeader -> 3.dp
        header -> spacing(n.str("gap","sm")).coerceIn(3.dp, 6.dp)
        n.str("gap") == "none" && children.any { it.str("kind") == "chat_timeline" } -> 0.dp
        else -> maxOf(8.dp, spacing(n.str("gap","sm")))
    }
    val gap = Arrangement.spacedBy(spacing)
    if (!row) {
        if (n.hasFloatingChatLayout()) {
            val dockInset = pluginSlotDockInset(slot.slot, LocalFloatingDockInset.current)
            val density = LocalDensity.current
            var composerHeightPx by remember(slot, n.str("key")) { mutableIntStateOf(0) }
            val composerHeight = with(density) { composerHeightPx.toDp() }
            val composers = children.filter { it.str("kind") == "chat_composer" }
            val backgroundChildren = children.filter { it.str("kind") != "chat_composer" }
            Box(frame.fillMaxSize()) {
                CompositionLocalProvider(LocalPluginBottomOverlayInset provides (composerHeight + dockInset)) {
                    Column(
                        Modifier.fillMaxSize(),
                        verticalArrangement = gap,
                        horizontalAlignment = if (n.str("align") == "center") Alignment.CenterHorizontally else Alignment.Start,
                    ) {
                        backgroundChildren.forEachIndexed { i, c ->
                            key(c.str("key", i.toString())) {
                                val grow = c.str("kind") == "chat_timeline" ||
                                    c.flag("grow", c.str("kind") == "diff_editor") ||
                                    c.str("size") == "flex"
                                Node(c, if (grow) Modifier.weight(1f) else Modifier)
                            }
                        }
                    }
                }
                Column(
                    Modifier.align(Alignment.BottomCenter)
                        .fillMaxWidth()
                        .padding(bottom = dockInset)
                        .onSizeChanged { composerHeightPx = it.height },
                ) {
                    composers.forEachIndexed { i, c ->
                        key(c.str("key", "composer-$i")) {
                            Node(c)
                        }
                    }
                }
            }
            return
        }
        val collapsible = kind == "collapsible"
        var open by remember(n.str("key")) { mutableStateOf(n.flag("default_open")) }
        Column(frame, verticalArrangement = if (n.str("justify") == "center")
            Arrangement.spacedBy(spacing, Alignment.CenterVertically) else gap,
            horizontalAlignment = if (n.str("align") == "center") Alignment.CenterHorizontally else Alignment.Start) {
            if (collapsible || n.str("title").isNotEmpty()) {
                val title = if (collapsible) Modifier.fillMaxWidth().clip(shape).clickable { open = !open }.heightIn(min = 40.dp).padding(vertical = 4.dp) else Modifier
                Row(title, horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (collapsible) PluginIcon(if (open) "chevron-down" else "chevron-right", palette.textSecondary, Modifier.size(16.dp))
                    if (n.str("icon").isNotBlank()) PluginIcon(n.str("icon"), color)
                    Text(n.str("title"), style = if (collapsible) MaterialTheme.typography.titleSmall else MaterialTheme.typography.titleMedium)
                    if (n.str("badge").isNotEmpty()) Text(n.str("badge"), color = palette.textSecondary, style = MaterialTheme.typography.labelSmall)
                }
            }
            if (n.str("subtitle").isNotEmpty()) Text(n.str("subtitle"),color = palette.textSecondary)
            if (!collapsible || open) children.forEachIndexed { i,c ->
                // 移动卡片按内容定高，不为桌面定高布局的弹性占位符保留空白。
                if (!(card && c.str("kind") == "spacer" && c.str("size") == "flex")) {
                    key(c.str("key",i.toString())) {
                        val grow = c.flag("grow",c.str("kind") in listOf("chat_timeline","diff_editor")) || c.str("size") == "flex"
                        Node(c,if (grow) Modifier.weight(1f) else Modifier)
                    }
                }
            }
        }
        return
    }

    val narrow = pluginViewportWidth(LocalSlotMaxWidth.current) < 600.dp
    val split = children.any { it.str("orientation") == "vertical" } && children.any { it.num("width") >= 180 }
    val toolbar = narrow && children.any { it.str("kind") == "segmented" || it.nodes("children").any { c -> c.str("kind") == "segmented" } } &&
        children.any { it.str("kind") == "input" || it.nodes("children").any { c -> c.str("kind") == "input" } }
    val wrap = n.flag("wrap", narrow && children.size > 3 && kind == "row")
    when {
        narrow && split -> Column(frame, verticalArrangement = gap) {
            children.forEach { child ->
                when {
                    child.str("orientation") == "vertical" -> HorizontalDivider()
                    child.flag("grow") -> Node(child,Modifier.weight(1f))
                    else -> Node(child,Modifier.fillMaxWidth().heightIn(max = 166.dp))
                }
            }
        }
        narrow && children.any { it.str("kind") == "tab_strip" && !it.flag("grow") } && children.size > 1 ->
            Column(frame.fillMaxWidth(), verticalArrangement = gap) {
                children.forEach { child ->
                    if (child.str("kind") == "tab_strip") Node(child, Modifier.fillMaxWidth())
                    else Row(Modifier.fillMaxWidth().pluginHorizontalScroll(), horizontalArrangement = Arrangement.End) {
                        Node(child)
                    }
                }
            }
        toolbar || wrap -> FlowRow(frame, horizontalArrangement = Arrangement.spacedBy(maxOf(spacing, 8.dp)),
            verticalArrangement = Arrangement.spacedBy(8.dp), itemVerticalAlignment = Alignment.CenterVertically) {
            Nodes(children)
        }
        else -> {
            val avatars = children.any { it.str("kind") == "avatar" && it.flag("overlap") } &&
                children.all { it.str("kind") == "avatar" }
            val arrangement = when {
                avatars -> Arrangement.spacedBy(if (header) (-6).dp else (-4).dp)
                n.str("justify") == "between" -> Arrangement.SpaceBetween
                n.str("justify") == "center" -> Arrangement.spacedBy(spacing, Alignment.CenterHorizontally)
                n.str("justify") == "end" -> Arrangement.spacedBy(spacing, Alignment.End)
                else -> gap
            }
            val renderRow: @Composable (Modifier, Dp?) -> Unit = { modifier, growLimit ->
                Row(modifier, horizontalArrangement = arrangement, verticalAlignment = Alignment.CenterVertically) {
                    children.forEachIndexed { i, c ->
                        // 仅折叠成员摘要中重复的头像组，人数、状态点和父级点击动作保留。
                        if (compactHeader && n.flag("right_panel_trigger") && c.str("kind") == "row" &&
                            c.nodes("children").all { it.str("kind") == "avatar" } &&
                            children.any { it.str("kind") == "text" }) return@forEachIndexed
                        key(c.str("key", i.toString())) {
                            val grow = c.flag("grow") || c.str("size") == "flex"
                            val bounds = when {
                                !grow -> Modifier
                                growLimit != null -> Modifier.widthIn(max = growLimit)
                                else -> Modifier.weight(1f)
                            }
                            // 先让 Row 分配固定栏和剩余宽度，再让每个子栏独立判断断点。
                            when {
                                split && grow -> MeasuredPluginViewport(bounds) { Node(c) }
                                split && c.num("width") > 0 ->
                                    MeasuredPluginViewport(Modifier.width(c.num("width").dp)) { Node(c) }
                                else -> Node(c, bounds)
                            }
                        }
                    }
                }
            }
            if (kind != "scroll" && children.any { it.str("kind") == "button" }) {
                // 在 padding 之后、horizontalScroll 之前测量，避免滚动轴的无限约束。
                MeasuredPluginViewport(frame) { width ->
                    val limit = scrollingToolbarGrowLimit(width, kind, wrap, children)
                    renderRow(if (limit == null) Modifier else Modifier.pluginHorizontalScroll(), limit)
                }
            } else {
                renderRow(frame, null)
            }
        }
    }
}

private val tabFade = 30.dp

internal fun tabStripFadeWidth(isStrip: Boolean, count: Int, canScrollForward: Boolean): Dp =
    if (isStrip && count > 1 && canScrollForward) tabFade else 0.dp

// 32dp 关闭按钮的 16dp 图标两侧各有 8dp 空白，尾部空白可以与遮罩重叠。
internal fun tabStripItemMaxWidth(viewport: Dp, closable: Boolean): Dp =
    (viewport - tabFade + if (closable) 8.dp else 6.dp).coerceAtLeast(0.dp)

@Composable
private fun PluginUi.Tabs(n: JsonObject) {
    val palette = TetherPalette
    val local = n.str("kind") == "tabs"
    val tabs = n.nodes(if (local) "tabs" else "items")
    val single = !local && tabs.size == 1 && slot.slot == "main_header"
    var selected by remember(n.str("active_tab")) { mutableStateOf(n.str("active_tab",tabs.firstOrNull()?.str("id").orEmpty())) }
    Column(Modifier.widthIn(max = pluginViewportWidth(LocalSlotMaxWidth.current))) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(2.dp)) {
            // 新建按钮固定在末端，只有话题列表滚动。为关闭图标预留可见空间。
            BoxWithConstraints(Modifier.weight(1f)) {
                val viewport = maxWidth
                val scroll = rememberScrollState()
                val strip = if (single) Modifier.fillMaxWidth() else Modifier.pluginHorizontalScroll(scroll)
                Row(strip, horizontalArrangement = Arrangement.spacedBy(if (local) 4.dp else 10.dp)) {
                    tabs.forEachIndexed { index, t ->
                        val id = t.str("id")
                        val active = if (local) id == selected else n.activeTab(t)
                        val payload = t.tabPayload()
                        val tint = if (active) palette.accentFg else palette.textSecondary
                        val closable = t.flag("closable") && n.containsKey("close_action_id")
                        // 按整枚标签限宽，由 Row 实测状态点、角标和关闭按钮后再分配标题宽度。
                        val bounds = when {
                            single -> Modifier.weight(1f)
                            !local && index < tabs.lastIndex -> Modifier.widthIn(max = tabStripItemMaxWidth(viewport, closable))
                            else -> Modifier.widthIn(max = viewport)
                        }
                        Row(
                            bounds.padding(vertical = 3.dp).clip(RoundedCornerShape(8.dp))
                                .background(if (active) palette.button else palette.insetBg)
                                .combinedClickable(role = Role.Tab, onClick = {
                                    if (local) selected = id else if (!active) send(n.str("select_action_id"), payload)
                                }, onDoubleClick = {
                                    send(n.str(if (active) "rename_action_id" else "select_action_id"), payload)
                                }).semantics { this.selected = active }
                                .heightIn(min = 32.dp).padding(start = 6.dp, end = if (closable) 0.dp else 6.dp),
                            horizontalArrangement = Arrangement.spacedBy(3.dp), verticalAlignment = Alignment.CenterVertically,
                        ) {
                            if (t.containsKey("dot_tone")) Node(buildJsonObject {
                                put("kind","dot"); put("tone",t.str("dot_tone")); put("pulse",t.flag("dot_pulse"))
                            })
                            if (t.str("icon").isNotBlank()) PluginIcon(t.str("icon"), tint, Modifier.size(15.dp))
                            Text(t.str("label"), if (single) Modifier.weight(1f)
                                else Modifier.weight(1f, fill = false).widthIn(max = n.num("tab_max_width",200).dp),
                                color = tint, style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            if (t.str("badge").isNotBlank()) Text(t.str("badge"), color = if (active) tint else tone(t.str("badge_tone","danger")),
                                style = MaterialTheme.typography.labelSmall)
                            if (closable) TouchIconButton({ send(n.str("close_action_id"), payload) }, Modifier.size(32.dp)) {
                                PluginIcon(t.str("close_icon","close"), tint, Modifier.size(16.dp), t.str("close_tooltip","关闭标签"))
                            }
                        }
                    }
                }
                // 独立绘制在滚动内容上层，不参与测量或点击命中；新建按钮在视口外。
                val fade = tabStripFadeWidth(!local && !single, tabs.size, scroll.canScrollForward)
                if (fade > 0.dp) {
                    Box(Modifier.matchParentSize(), contentAlignment = Alignment.CenterEnd) {
                        Box(Modifier.width(fade).fillMaxHeight().background(Brush.horizontalGradient(
                            0f to Color.Transparent,
                            0.50f to palette.surfaceBg.copy(alpha = 0.88f),
                            0.80f to palette.surfaceBg,
                            1f to palette.surfaceBg,
                        )))
                    }
                }
            }
            if (n.containsKey("add_action_id")) TouchIconButton({ fire(n,"add_") }, Modifier.size(32.dp)) {
                PluginIcon("plus", palette.button, contentDescription = n.str("add_tooltip","新建标签"))
            }
        }
        Nodes(tabs.find { it.str("id") == selected }?.nodes("children").orEmpty())
    }
}
