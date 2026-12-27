@file:OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
package xyz.tether.mobile

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.*
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*
import kotlinx.serialization.json.*

import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.text.selection.SelectionContainer
import kotlinx.coroutines.sync.withLock
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation

// 整页替换构成一次分页响应。普通消息补丁或其他时间线的更新不结束等待。
internal fun PluginEvent.invalidatesJump(timeline: String, anchor: String, target: String): Boolean {
    fun JsonObject.findTimeline(): JsonObject? {
        if (str("kind") == "chat_timeline" && str("key") == timeline && str("anchor_key") == anchor) return this
        return (nodes("children") + nodes("tabs")).firstNotNullOfOrNull { it.findTimeline() }
    }
    val page = if (root != null) root.findTimeline()
        else node?.findTimeline() ?: return false
    if (page == null) return true
    return page.nodes("items").none { it.str("key") == target } ||
        page.nodes("minimap").any { it.str("id") == target && !it.flag("loaded",true) }
}

// 目录内容和跳转由时间线提供，宿主只在当前槽位的工具栏呈现入口。
internal class TimelineDirectory {
    class Menu(val anchor: String, val entries: List<JsonObject>, val select: (JsonObject) -> Unit)

    var current by mutableStateOf<Menu?>(null)
        private set

    fun attach(anchor: String, entries: List<JsonObject>, select: (JsonObject) -> Unit): () -> Unit {
        val menu = Menu(anchor, entries, select)
        current = menu
        return { if (current === menu) current = null }
    }
}

@Composable
internal fun PluginUi.Timeline(n: JsonObject) {
    val anchor = n.str("key")+"|"+n.str("anchor_key")
    val state = anchors.getOrPut(anchor) { LazyListState() }
    val items = n.nodes("header") + n.nodes("items") + n.nodes("footer")
    val stick = n.flag("stick_to_bottom",true)
    var follow by remember(anchor,stick) { mutableStateOf(stick && !state.canScrollForward) }
    var previousStick by remember(anchor) { mutableStateOf(stick) }
    var jump by remember(anchor) { mutableStateOf<String?>(null) }
    LaunchedEffect(anchor,slot) {
        host.endpoint.liveEvents.collect { event ->
            if (jump == null || event.hostKey != host.host) return@collect
            val e = event.frame.payload as? PluginEvent ?: return@collect
            if (e.id != slot.id || e.slot != slot.slot) return@collect
            if (e.invalidatesJump(n.str("key"),n.str("anchor_key"),jump.orEmpty())) jump = null
        }
    }
    LaunchedEffect(state,stick) {
        snapshotFlow { state.isScrollInProgress }.collect { moving ->
            if (moving) follow = false else if (stick && !state.canScrollForward) follow = true
        }
    }
    var viewportHeight by remember(anchor) { mutableIntStateOf(0) }
    val bottomOverlay = LocalPluginBottomOverlayInset.current
    LaunchedEffect(items,n["minimap"],jump,stick,anchor,viewportHeight,bottomOverlay) {
        if (stick && !previousStick) {
            follow = true
            jump = null
        }
        previousStick = stick
        val target = items.indexOfFirst { it.str("key") == jump }
        if (target >= 0 && n.nodes("minimap").none { it.str("id") == jump && !it.flag("loaded",true) }) {
            follow = false
            state.scrollToItem(target)
            jump = null
        } else if (follow && stick && items.isNotEmpty()) state.scrollToItem(items.lastIndex,100000)
    }
    val index = n.nodes("minimap")
    if (index.isNotEmpty()) {
        DisposableEffect(directory, anchor, index, stick) {
            val detach = directory.attach(anchor, index) { entry ->
                follow = false
                jump = entry.str("id")
                if (!entry.flag("loaded", true)) fire(entry, "on_jump_unloaded_")
            }
            onDispose(detach)
        }
    }
    val slotWidth = pluginViewportWidth(LocalSlotMaxWidth.current)
    Box(Modifier.widthIn(max = slotWidth).fillMaxWidth().heightIn(max = LocalConfiguration.current.screenHeightDp.dp).fillMaxHeight()) {
        LazyColumn(Modifier.fillMaxSize().onSizeChanged { viewportHeight = it.height }, state,
            contentPadding = PaddingValues(start = 10.dp, end = 10.dp, top = 8.dp, bottom = 18.dp + bottomOverlay),
            verticalArrangement = Arrangement.spacedBy(8.dp)) {
            itemsIndexed(items,key = { i,item -> item.str("key","#$i") }) { _,item -> Node(item) }
        }
        if (n.arr("items").isEmpty()) n.obj("empty_state")?.let { empty ->
            BoxWithConstraints(Modifier.fillMaxSize().padding(bottom = bottomOverlay)) {
                Column(
                    Modifier.fillMaxWidth()
                        .verticalScroll(rememberScrollState())
                        .heightIn(min = maxHeight)
                        .padding(horizontal = 16.dp, vertical = 12.dp),
                    verticalArrangement = Arrangement.Center,
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Node(empty)
                }
            }
        }
    }
}

@Composable
private fun PluginUi.Source(turn: JsonObject, process: Boolean, files: Boolean) {
    val id = turn.str("session_id")
    val request = turn.str("request_id")
    val connection by host.endpoint.state.collectAsState()
    LaunchedEffect(id,request,connection.phase) {
        if (connection.phase != ConnectionPhase.CONNECTED) return@LaunchedEffect
        runCatching {
            sourceLocks.getOrPut(id) { kotlinx.coroutines.sync.Mutex() }.withLock {
                if (id !in sources) sources[id] = emptyList()
                do {
                val history = sources[id].orEmpty()
                if (history.any { it.requestId == request && it.kind is SessionEventKind.Prompt }) break
                val before = history.firstOrNull()?.id
                val result = host.endpoint.rpc("core.list_session_events",host.host,buildJsonObject {
                    put("session_id",id); put("limit",TIMELINE_WINDOW_SIZE)
                    before?.let { put("before_id",it) }
                })
                val page = withContext(Dispatchers.Default) { decodeTimelineWindow(result,id,before) }
                sources[id] = (page.events + sources[id].orEmpty()).distinctBy { it.id }
                } while (page.hasOlder && page.events.isNotEmpty() && page.events.first().id != before)
            }
        }
    }
    val history = sources[id]
    val events = remember(history,request) { history.orEmpty().filter { it.requestId == request } }
    val completed = events.mapNotNull { it.kind as? SessionEventKind.Completed }
    if (process) aggregateTimeline(events).forEach { group ->
        if (group.steps.isNotEmpty()) TimelineSteps(group.steps,completed.isEmpty(),connection.sessionState.sessions[id]?.runnerId.orEmpty())
    }
    if (files) completed.flatMap { it.changedFiles }.forEach { Text(it,color = TetherPalette.button) }
}

@Composable
internal fun PluginUi.Message(n: JsonObject) {
    val user = n.str("role") == "user"
    val style = n.str("appearance")
    val palette = TetherPalette
    val cardTone = n.str("card_tone")
    val tint = tone(if (style == "danger" || style == "warning") style else cardTone)
    val shape = RoundedCornerShape(18.dp)
    val bg = when {
        style == "danger" || style == "warning" || cardTone.isNotBlank() -> palette.softBackground(tint)
        user -> palette.insetBg
        else -> Color.Transparent
    }
    Column(Modifier.fillMaxWidth(),horizontalAlignment = if (user) Alignment.End else Alignment.Start) {
        val card = if (cardTone.isNotBlank()) Modifier.background(tint.copy(alpha = .035f), shape) else Modifier
        val dense = style == "compact" && cardTone.isBlank()
        Column(card.background(bg,shape).padding(horizontal = if (dense) 4.dp else 10.dp, vertical = if (dense) 4.dp else 7.dp),
            verticalArrangement = Arrangement.spacedBy(5.dp)) {
            n.obj("sender")?.let { sender ->
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    PluginAvatar(sender, sender.str("name"), 22, tone(sender.str("avatar_tone", "accent")),
                        prefix = "avatar_", defaultShape = "squircle")
                    Text(sender.str("name"), Modifier.widthIn(max = 130.dp), color = palette.textPrimary,
                        style = MaterialTheme.typography.titleSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    sender.nodes("badges").forEach { Node(it.merge { put("kind","badge") }) }
                    val detail = listOf(sender.str("model"), sender.str("subtitle")).filter(String::isNotBlank).joinToString(" · ")
                    if (detail.isNotBlank()) Text(detail, Modifier.weight(1f, fill = false), color = palette.textSecondary,
                        maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.labelSmall)
                }
            }
            n.arr("directions").forEach { Text(it.jsonPrimitive.content, color = if (cardTone.isBlank()) palette.textSecondary else tint, style = MaterialTheme.typography.labelMedium) }
            n.obj("reply_to")?.let {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    PluginIcon("reply", palette.textSecondary, Modifier.size(14.dp))
                    Text(it.str("label"), color = palette.textSecondary, maxLines = 2, overflow = TextOverflow.Ellipsis,
                        style = MaterialTheme.typography.bodySmall)
                }
            }
            if (n.flag("collapsed")) Text(n.str("collapsed_preview"),maxLines = 3)
            else {
                val process = n["process_groups"] !is JsonArray
                val files = n["changed_files"] !is JsonArray
                if (process || files) n.obj("source_turn")?.let { Source(it,process,files) }
                n.nodes("process_groups").forEach { g ->
                    var expanded by remember(g.str("id")) { mutableStateOf(false) }
                    Row(Modifier.clip(RoundedCornerShape(10.dp)).clickable { expanded = !expanded }.heightIn(min = 36.dp).padding(vertical = 3.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                        PluginIcon(if (expanded) "chevron-down" else "chevron-right", palette.textSecondary, Modifier.size(14.dp))
                        Text("思考与工具 · ${g.arr("items").size} 步", color = palette.textSecondary, style = MaterialTheme.typography.labelMedium)
                    }
                    if (expanded) g.nodes("items").forEach { item ->
                        Text(item.str("text",item.str("tool_name")+" "+item.str("summary")),
                            color = if (item.flag("ok",true)) palette.textSecondary else palette.errorText)
                    }
                }
                val content = n.str("content")
                if (content.isNotEmpty()) {
                    if (n.str("content_format",if (n.str("role") == "assistant") "markdown" else "plain") == "markdown") MarkdownText(content)
                    else SelectionContainer { Text(content) }
                }
                n.nodes("images").forEach { PluginImage(it) }
                n.arr("changed_files").forEach { Text(it.jsonPrimitive.content,color = palette.button) }
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalArrangement = Arrangement.spacedBy(3.dp),
                itemVerticalAlignment = Alignment.CenterVertically) {
                if (n.str("timestamp").isNotBlank()) Text(n.str("timestamp"), style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
                if (n.str("status_detail").isNotBlank()) Text(n.str("status_detail"), style = MaterialTheme.typography.labelSmall, color = tone(n.str("status_tone","muted")))
                // 触屏没有悬停状态，时间与 actions_visibility=hover 的操作也直接展示。
                Nodes(n.nodes("tags"))
                CompositionLocalProvider(LocalPluginButtonSize provides PluginButtonSize.Message) {
                    Nodes(n.nodes("actions"))
                }
                if (n.str("copy_text").isNotEmpty()) {
                    val clipboard = LocalClipboard.current
                    val size = PluginButtonSize.Message
                    Row(Modifier.padding(vertical = 3.dp).clip(RoundedCornerShape(size.radius))
                        .background(palette.insetBg).clickable(role = Role.Button) {
                            host.scope.launch {
                                clipboard.setClipEntry(ClipEntry(android.content.ClipData.newPlainText("消息",n.str("copy_text"))))
                            }
                        }.heightIn(min = size.height).padding(horizontal = 8.dp),
                        horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
                        PluginIcon("copy", palette.textSecondary, Modifier.size(size.icon))
                        Text("复制", style = MaterialTheme.typography.labelMedium, color = palette.textSecondary)
                    }
                }
            }
        }
    }
}

internal data class ComposerHeightBudget(val maxHeight: Dp, val auxMaxHeight: Dp)

internal fun pluginComposerHeightBudget(availableHeight: Dp, screenHeight: Dp): ComposerHeightBudget {
    val screenCap = (screenHeight * .6f).coerceAtLeast(0.dp)
    val budget = if (availableHeight.value.isFinite()) minOf(availableHeight.coerceAtLeast(0.dp), screenCap) else screenCap
    val minMainHeight = minOf(budget, 112.dp)
    val auxCap = minOf((budget - minMainHeight).coerceAtLeast(0.dp), budget * .55f)
    return ComposerHeightBudget(maxHeight = budget, auxMaxHeight = auxCap)
}

internal fun pluginComposerBottomPadding(dockInset: Dp): Dp =
    if (dockInset > 0.dp) 2.dp else 8.dp

// 仅参与 Compose 命中测试以阻断向重叠兄弟节点（底层消息流）的穿透；
// 不消费指针变化，以免在 Final 阶段取消内部 Button/TouchIconButton/verticalScroll 的手势。
private fun Modifier.blockCardPointerPassThrough(): Modifier = pointerInput(Unit) {}

@Composable
internal fun PluginUi.Composer(n: JsonObject) {
    val palette = TetherPalette
    val dockInset = pluginSlotDockInset(slot.slot, LocalFloatingDockInset.current)
    val bottomPadding = pluginComposerBottomPadding(dockInset)
    val cardShape = RoundedCornerShape(24.dp)
    val auxShape = RoundedCornerShape(18.dp)
    val cardBorder = if (palette.dark) Color.White.copy(alpha = 0.10f) else Color.Black.copy(alpha = 0.06f)
    val screenHeight = LocalConfiguration.current.screenHeightDp.dp
    val replyTo = n.obj("reply_to")
    val queue = n.obj("queue")
    val controls = n.nodes("controls")
    val hasAux = replyTo != null || queue != null || controls.isNotEmpty()
    val auxCard = Modifier.fillMaxWidth()
        .shadow(6.dp, auxShape, ambientColor = Color.Black.copy(0.04f), spotColor = Color.Black.copy(0.06f))
        .clip(auxShape)
        .background(palette.surfaceBg, auxShape)
        .border(0.75.dp, cardBorder, auxShape)
        .blockCardPointerPassThrough()
    BoxWithConstraints(Modifier.fillMaxWidth().padding(bottom = bottomPadding)) {
        val budget = pluginComposerHeightBudget(maxHeight, screenHeight)
        Column(
            Modifier.fillMaxWidth()
                .heightIn(max = budget.maxHeight),
        ) {
            if (hasAux && budget.auxMaxHeight > 0.dp) {
                // 辅助区按实际可用高度动态限高并整体滚动，水平与上下留白置于滚动容器内以保护轻阴影。
                Column(
                    Modifier.fillMaxWidth()
                        .heightIn(max = budget.auxMaxHeight)
                        .verticalScroll(rememberScrollState())
                        .padding(start = 13.dp, end = 13.dp, top = 8.dp, bottom = 6.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    replyTo?.let { quote ->
                        Row(
                            auxCard.padding(start = 12.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            PluginIcon("reply", palette.textSecondary, Modifier.size(16.dp))
                            Text(quote.str("label"), Modifier.weight(1f), maxLines = 2,
                                style = MaterialTheme.typography.bodySmall, overflow = TextOverflow.Ellipsis)
                            TouchIconButton({ fire(quote,"cancel_") }, Modifier.size(36.dp)) {
                                PluginIcon("close", palette.textSecondary, contentDescription = "取消回复")
                            }
                        }
                    }
                    queue?.let { q ->
                        var open by remember { mutableStateOf(false) }
                        Column(
                            auxCard.padding(horizontal = 12.dp, vertical = 6.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Row(
                                    Modifier.clip(RoundedCornerShape(10.dp)).clickable { open = !open }
                                        .heightIn(min = 34.dp).padding(horizontal = 4.dp, vertical = 2.dp),
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Text(q.str("title"), style = MaterialTheme.typography.labelMedium, color = palette.button)
                                    PluginIcon(if (open) "chevron-down" else "chevron-right", palette.button, Modifier.size(15.dp))
                                }
                                q.obj("resume")?.let { PluginButton(it) }
                            }
                            if (open) q.nodes("items").forEach { item ->
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Text(listOf(item.str("target"),item.str("preview"),item.str("paused_hint"),
                                        if (item.num("image_count")>0) "${item.num("image_count")} 张图" else "").filter(String::isNotBlank).joinToString(" "),
                                        Modifier.weight(1f), style = MaterialTheme.typography.bodySmall)
                                    item.obj("resume")?.let { PluginButton(it) }
                                    TextButton({ fire(item,"remove_") }) { Text("移除") }
                                }
                            }
                        }
                    }
                    if (controls.isNotEmpty()) {
                        val card = controls[n.num("active_control_index").coerceIn(0,controls.lastIndex)]
                        key(card.str("id")) {
                            Column(
                                auxCard.padding(horizontal = 12.dp, vertical = 10.dp),
                                verticalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Text(card.str("title")+" "+card.str("actor"),style = MaterialTheme.typography.titleMedium)
                                if (controls.size > 1) Row(
                                    Modifier.clip(RoundedCornerShape(10.dp)).clickable { fire(n,"next_control_") }
                                        .heightIn(min = 34.dp).padding(horizontal = 4.dp, vertical = 2.dp),
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Text("还有 ${controls.size-1} 项待处理", style = MaterialTheme.typography.labelMedium, color = palette.button)
                                    PluginIcon("chevron-right", palette.button, Modifier.size(15.dp))
                                }
                                if (card.str("kind") == "approval") {
                                    Text(card.str("detail"),Modifier.heightIn(max = 130.dp).verticalScroll(rememberScrollState()),fontFamily = FontFamily.Monospace)
                                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) { card.nodes("options").forEach { PluginButton(it) } }
                                } else Questions(card)
                                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) { Nodes(card.nodes("extra_actions")) }
                            }
                        }
                    }
                }
            }
            Column(
                Modifier.fillMaxWidth()
                    .weight(1f, fill = false)
                    .padding(horizontal = 13.dp)
                    .shadow(10.dp, cardShape, ambientColor = Color.Black.copy(0.05f), spotColor = Color.Black.copy(0.07f))
                    .clip(cardShape)
                    .background(palette.surfaceBg, cardShape)
                    .border(0.75.dp, cardBorder, cardShape)
                    .blockCardPointerPassThrough()
                    .padding(horizontal = 10.dp, vertical = 6.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                // 多行文本与图片预览超出可用高度时由编辑区内部滚动，保持底部操作行始终可见。
                Box(
                    Modifier.fillMaxWidth()
                        .weight(1f, fill = false)
                        .verticalScroll(rememberScrollState()),
                ) {
                    Editor(n)
                }
                val leading = n.nodes("leading_actions")
                val trailing = n.nodes("trailing_actions")
                if (leading.isNotEmpty() || trailing.isNotEmpty()) {
                    CompositionLocalProvider(LocalPluginButtonSize provides PluginButtonSize.Composer) {
                        FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End),
                            verticalArrangement = Arrangement.spacedBy(4.dp), itemVerticalAlignment = Alignment.CenterVertically) {
                            Nodes(leading)
                            Spacer(Modifier.weight(1f))
                            Nodes(trailing)
                        }
                    }
                }
                n.obj("footer")?.let { Node(it) }
            }
        }
    }
}

@Composable
private fun PluginUi.Questions(card: JsonObject) {
    val selections = remember { mutableStateMapOf<String,List<String>>() }
    val custom = remember { mutableStateMapOf<String,String>() }
    val questions = card.nodes("questions")
    Text(card.str("message"))
    if (questions.isEmpty()) Text("暂无问题")
    questions.forEach { q ->
        val id = q.str("id")
        val selected = selections[id].orEmpty()
        Text(q.str("header")+" "+q.str("prompt"))
        q.nodes("options").forEach { option ->
            val v = option.str("value")
            FilterChip(v in selected, {
                selections[id] = when {
                    v in selected -> selected - v
                    q.flag("multi_select") -> selected + v
                    else -> listOf(v)
                }
            }, { Text(option.str("label")+" "+option.str("description")) },
                modifier = Modifier.heightIn(min = 34.dp), shape = RoundedCornerShape(9.dp), border = null,
                colors = FilterChipDefaults.filterChipColors(
                    containerColor = TetherPalette.insetBg, labelColor = TetherPalette.textPrimary,
                    selectedContainerColor = TetherPalette.button, selectedLabelColor = TetherPalette.accentFg,
                ))
        }
        if (q.flag("allow_custom") || q.arr("options").isEmpty()) OutlinedTextField(custom[id].orEmpty(),
            { custom[id] = it }, colors = pluginFieldColors(), visualTransformation = if (q.flag("secret")) PasswordVisualTransformation() else VisualTransformation.None)
    }
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Button({
            send(card.str("submit_action_id"),buildJsonObject {
                when(val payload = card["submit_payload"]) {
                    null,JsonNull -> Unit
                    is JsonObject -> payload.forEach { (k,v) -> put(k,v) }
                    else -> put("value",payload)
                }
                putJsonArray("answers") {
                    questions.forEach { q -> addJsonObject {
                        val id = q.str("id")
                        put("id",id)
                        put("selected",JsonArray(selections[id].orEmpty().map(::JsonPrimitive)))
                        custom[id]?.takeIf { it.isNotBlank() }?.let { put("custom_text",it) }
                    } }
                }
            })
        }, modifier = Modifier.height(36.dp), contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp), enabled = questions.isNotEmpty() && questions.all {
            selections[it.str("id")].orEmpty().isNotEmpty() || !custom[it.str("id")].isNullOrBlank()
        }) { Text("提交") }
        if (card.containsKey("skip_action_id")) TextButton({ fire(card,"skip_") }, Modifier.height(36.dp)) { Text("跳过") }
    }
}
