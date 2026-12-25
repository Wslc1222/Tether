package xyz.tether.mobile

import android.content.ClipData
import android.content.ClipboardManager
import androidx.compose.animation.core.*
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Build
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.nestedscroll.*
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.text.DateFormat
import java.util.Date

internal data class TimelineEntry(
    val event: SessionEvent,
    val mergedText: String? = null,
    val steps: List<TimelineEntry> = emptyList(),
)

internal fun aggregateTimeline(events: List<SessionEvent>): List<TimelineEntry> = buildList {
    var index = 0
    while (index < events.size) {
        val event = events[index]
        when (event.kind) {
            is SessionEventKind.ThoughtDelta, is SessionEventKind.ToolCall -> {
                val steps = buildList {
                    while (index < events.size && events[index].requestId == event.requestId) {
                        val current = events[index]
                        when (current.kind) {
                            is SessionEventKind.ThoughtDelta -> {
                                val text = buildString {
                                    while (index < events.size && events[index].requestId == event.requestId) {
                                        val thought = events[index].kind as? SessionEventKind.ThoughtDelta ?: break
                                        append(thought.text)
                                        index++
                                    }
                                }
                                if (text.isNotBlank()) add(TimelineEntry(current, text))
                            }
                            is SessionEventKind.ToolCall -> {
                                add(TimelineEntry(current))
                                index++
                            }
                            else -> break
                        }
                    }
                }
                if (steps.isNotEmpty()) add(TimelineEntry(event, steps = steps))
            }
            is SessionEventKind.AssistantDelta -> {
                val text = buildString {
                    while (index < events.size && events[index].requestId == event.requestId) {
                        val assistant = events[index].kind as? SessionEventKind.AssistantDelta ?: break
                        append(assistant.text)
                        index++
                    }
                }
                if (text.isNotBlank()) add(TimelineEntry(event, text))
            }
            is SessionEventKind.Completed -> {
                val previous = lastOrNull()
                val summary = event.kind.summary.takeUnless {
                    previous?.event?.requestId == event.requestId && previous?.mergedText?.trim() == it.trim()
                }
                add(TimelineEntry(event, summary))
                index++
            }
            else -> {
                add(TimelineEntry(event))
                index++
            }
        }
    }
}

@Composable
internal fun SessionTimeline(
    onReading: (Boolean) -> Unit,
    window: TimelineWindow?,
    listState: LazyListState,
    runnerId: String,
    runnerName: String,
    running: Boolean,
    loading: Boolean,
    connected: Boolean,
    error: String?,
    onOlder: () -> Unit,
    onLatest: () -> Unit,
    modifier: Modifier = Modifier,
    plugins: List<PluginSummary> = emptyList(),
) {
    val palette = LocalTetherPalette.current
    val pluginNames = remember(plugins) { plugins.associate { it.id to it.name } }
    val events = window?.events.orEmpty()
    val entries = remember(events) { aggregateTimeline(events) }
    if (entries.isEmpty() && window?.hasOlder != true && window?.hasNewer != true) {
        Box(modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            Column(
                Modifier.padding(22.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (loading) {
                    CircularProgressIndicator(modifier = Modifier.size(24.dp), strokeWidth = 2.dp)
                } else {
                    Text(
                        error ?: if (connected) "暂无会话记录" else "主机连接已断开",
                        style = MaterialTheme.typography.bodyMedium,
                        color = palette.textSecondary,
                    )
                    if (connected && error != null) ActionPill("重试", onClick = onLatest)
                }
            }
        }
        return
    }
    val reading by rememberUpdatedState(onReading)
    val drag = remember(listState) {
        object : NestedScrollConnection {
            override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource): Offset {
                if (source == NestedScrollSource.UserInput && listState.isScrollInProgress && consumed.y != 0f) {
                    // reverseLayout 下手指下拖查看更早的消息。
                    reading(consumed.y > 0 && listState.canScrollBackward)
                }
                return Offset.Zero
            }
        }
    }
    LazyColumn(
        modifier = modifier.nestedScroll(drag).fillMaxWidth().background(palette.canvasBg),
        state = listState,
        reverseLayout = true,
        contentPadding = PaddingValues(horizontal = 18.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (window?.hasNewer == true) {
            item(key = "timeline-latest") {
                Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                    ActionPill("回到最新", icon = "chevron-down", enabled = connected && !loading, onClick = onLatest)
                }
            }
        }
        items(entries.asReversed(), key = { it.event.id }) { entry ->
            if (entry.steps.isNotEmpty()) {
                TimelineSteps(entry.steps, running && entry == entries.lastOrNull(), runnerId)
            } else TimelineEntryRow(entry, runnerName, running && entry == entries.lastOrNull(), pluginNames)
        }
        if (window?.hasOlder == true || error != null) {
            item(key = "timeline-older") {
                Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                    if (error != null) Text(error, style = MaterialTheme.typography.labelSmall, color = palette.statusErr)
                    if (window?.hasOlder == true) {
                        ActionPill(if (loading) "正在加载…" else "加载更早记录", icon = "chevron-up",
                            enabled = connected && !loading, onClick = onOlder)
                    }
                }
            }
        }
    }
}

internal fun promptSourceLabel(sender: String, pluginNames: Map<String, String>): String = when (sender.lowercase()) {
    "mobile", "android" -> "手机"
    "", "你", "本地", "local", "user" -> "本地"
    else -> if (sender.startsWith("plugin:")) {
        val id = sender.removePrefix("plugin:").substringBefore(':')
        pluginNames[id]?.takeIf(String::isNotBlank) ?: "插件"
    } else sender
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun TimelineEntryRow(
    entry: TimelineEntry, runnerName: String,
    running: Boolean, pluginNames: Map<String, String>,
) {
    val palette = LocalTetherPalette.current
    val event = entry.event
    when (val kind = event.kind) {
        is SessionEventKind.Prompt -> {
            val source = promptSourceLabel(kind.sender, pluginNames)
            val time = remember(event.timestampMs) {
                DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(event.timestampMs))
            }
            val shape = RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp, bottomStart = 20.dp, bottomEnd = 5.dp)
            Column(Modifier.fillMaxWidth().padding(start = 36.dp), horizontalAlignment = Alignment.End,
                verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(Modifier.padding(end = 6.dp), verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                    if (source == "手机") PluginIcon("smartphone", palette.textSecondary, Modifier.size(13.dp))
                    Text("$source · $time", style = MaterialTheme.typography.labelSmall, color = palette.textSecondary,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                Column(Modifier.widthIn(max = 520.dp).background(palette.userBubble, shape)
                    .padding(horizontal = 15.dp, vertical = 11.dp)) {
                    if (kind.text.isNotBlank()) {
                        SelectionContainer { Text(kind.text, color = Color.White, style = MaterialTheme.typography.bodyLarge) }
                    }
                    kind.images.forEach { image ->
                        Row(Modifier.padding(top = 5.dp), verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            PluginIcon("image", Color.White, Modifier.size(17.dp), "截图")
                            Text(image.name ?: image.path.substringAfterLast('/'),
                                color = Color.White.copy(.85f), style = MaterialTheme.typography.labelSmall)
                        }
                    }
                }
            }
        }
        is SessionEventKind.AssistantDelta -> {
            Column(Modifier.fillMaxWidth().padding(horizontal = 2.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Box(Modifier.size(28.dp).background(palette.insetBg, CircleShape), contentAlignment = Alignment.Center) {
                        PluginIcon("square-terminal", palette.button, Modifier.size(16.dp))
                    }
                    Text(runnerName.ifBlank { "Agent" }, Modifier.weight(2f, fill = false), style = MaterialTheme.typography.titleSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    val time = remember(event.timestampMs) {
                        DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(event.timestampMs))
                    }
                    Text(time, Modifier.weight(1f), style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
                    if (running) StatusPill("运行中", palette.statusOk)
                }
                MarkdownText(entry.mergedText.orEmpty())
            }
        }
        is SessionEventKind.ThoughtDelta, is SessionEventKind.ToolCall -> Unit
        is SessionEventKind.Completed -> {
            Column(
                Modifier.fillMaxWidth().padding(horizontal = 2.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                entry.mergedText?.takeIf { it.isNotBlank() }?.let { MarkdownText(it) }
                Text("已完成", color = palette.statusOk, style = MaterialTheme.typography.labelMedium)
                if (kind.changedFiles.isNotEmpty()) {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        for (path in kind.changedFiles) {
                            val shape = RoundedCornerShape(18.dp)
                            Row(
                                Modifier.background(palette.surfaceBg, shape)
                                    .padding(horizontal = 12.dp, vertical = 8.dp),
                                horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically,
                            ) {
                                PluginIcon("file-text", palette.textSecondary, Modifier.size(16.dp))
                                SelectionContainer {
                                    Text(path, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall,
                                        color = palette.textBody)
                                }
                            }
                        }
                    }
                }
            }
        }
        is SessionEventKind.Failed -> {
            Column(
                Modifier.fillMaxWidth().padding(horizontal = 2.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text("执行失败", color = palette.statusErr, style = MaterialTheme.typography.labelMedium)
                if (kind.message.isNotBlank()) MarkdownText(kind.message)
            }
        }
        SessionEventKind.Cancelled -> {
            Text(
                "已停止",
                color = palette.textSecondary,
                style = MaterialTheme.typography.labelMedium,
                modifier = Modifier.padding(horizontal = 2.dp),
            )
        }
    }
}

@Composable
internal fun TimelineSteps(steps: List<TimelineEntry>, running: Boolean, runnerId: String) {
    val palette = TetherPalette
    var expanded by rememberSaveable { mutableStateOf(false) }
    val last = steps.last()
    val summary = when (val kind = last.event.kind) {
        is SessionEventKind.ToolCall -> listOf(kind.toolName, kind.summary).filter(String::isNotBlank).joinToString(" · ")
        else -> last.mergedText.orEmpty()
    }.replace(Regex("""\s+"""), " ").trim()
    val shimmer = if (running) rememberInfiniteTransition(label = "思考").animateFloat(-.4f, 1f,
        infiniteRepeatable(tween(1600, easing = LinearEasing)), label = "流光") else null
    Column(Modifier.fillMaxWidth().drawBehind {
        if (expanded) drawLine(palette.button.copy(.38f), Offset.Zero, Offset(0f, size.height), 2.dp.toPx())
        shimmer?.let {
            val x = it.value * size.width
            val clear = palette.mint.copy(0f)
            drawRoundRect(Brush.horizontalGradient(listOf(clear, palette.mint.copy(.12f), clear),
                x, x + size.width * .4f + 1f))
        }
    }) {
        Column(
            Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(12.dp))
                .clickable(role = Role.Button) { expanded = !expanded }
                .semantics { stateDescription = if (expanded) "已展开" else "已折叠" }
                .padding(horizontal = 11.dp, vertical = 8.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                PluginIcon("activity", palette.button, Modifier.size(16.dp))
                Text("思考与工具 · ${if (running) "" else "已完成 "}${steps.size} 步",
                    Modifier.weight(1f), style = MaterialTheme.typography.labelMedium, color = palette.button)
                Text(if (expanded) "收起" else "展开", style = MaterialTheme.typography.labelSmall, color = palette.button)
                Icon(if (expanded) Icons.Filled.KeyboardArrowUp else Icons.AutoMirrored.Filled.KeyboardArrowRight, null,
                    Modifier.size(15.dp), palette.button)
            }
            if (summary.isNotBlank() && !expanded) Text(
                summary, Modifier.padding(top = 4.dp), color = palette.textSecondary,
                style = MaterialTheme.typography.labelSmall, maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
        }
        if (expanded) Column(Modifier.padding(start = 12.dp, end = 12.dp, bottom = 10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)) {
            steps.forEach { step ->
                val kind = step.event.kind
                if (kind is SessionEventKind.ToolCall) {
                    val tint = when (kind.ok) {
                        true -> palette.statusOk
                        false -> palette.statusErr
                        null -> RunnerColor(runnerId)
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(7.dp), verticalAlignment = Alignment.CenterVertically) {
                        Icon(if (kind.ok == true) Icons.Filled.Check else Icons.Filled.Build,
                            when (kind.ok) { true -> "成功"; false -> "失败"; null -> "工具调用" }, Modifier.size(15.dp), tint)
                        Text(kind.toolName, style = MaterialTheme.typography.labelMedium)
                    }
                    if (kind.summary.isNotBlank()) SelectionContainer {
                        Text(kind.summary, color = palette.textSecondary, style = MaterialTheme.typography.bodySmall)
                    }
                } else step.mergedText?.let { MarkdownText(it) }
            }
        }
    }
}

private data class MarkdownBlock(val text: String, val language: String? = null)

private val blockFence = Regex("""^\s*(`{3,}|~{3,})\s*(.*)$""")
private val heading = Regex("""^(#{1,6})\s+(.+)$""")
private val unorderedItem = Regex("""^(\s*)[-*+]\s+""")
private val inlineMarkdown = Regex("""`([^`\n]+)`|\*\*([^*\n]+)\*\*|__([^_\n]+)__|(?<!\*)\*([^*\n]+)\*|\[([^\]\n]+)]\(([^\s)]+)\)""")
private val codeToken = Regex(
    """(//[^\n]*|#[^\n]*)|("(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*')|\b(abstract|as|async|await|break|case|catch|class|const|continue|def|else|enum|export|false|fn|for|fun|function|if|import|interface|let|match|mod|new|null|object|override|package|pub|return|static|struct|suspend|throw|true|try|use|val|var|when|while)\b|\b(\d+(?:\.\d+)?)\b""",
)

@Composable
internal fun MarkdownText(text: String) {
    val palette = LocalTetherPalette.current
    val blocks = remember(text) {
        buildList {
            val current = StringBuilder()
            var fence: String? = null
            var language = ""
            text.lineSequence().forEach { line ->
                val match = blockFence.matchEntire(line)
                val openFence = fence
                when {
                    openFence == null && match != null -> {
                        if (current.isNotEmpty()) add(MarkdownBlock(current.toString().trimEnd()))
                        current.clear()
                        fence = match.groupValues[1]
                        language = match.groupValues[2].take(48)
                    }
                    openFence != null && match != null && match.groupValues[1].startsWith(openFence) &&
                        match.groupValues[2].isBlank() -> {
                        add(MarkdownBlock(current.toString().trimEnd('\n'), language))
                        current.clear()
                        fence = null
                    }
                    else -> current.appendLine(line)
                }
            }
            if (current.isNotEmpty()) add(MarkdownBlock(current.toString().trimEnd(), if (fence == null) null else language))
        }
    }
    SelectionContainer {
        Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            blocks.forEach { block ->
                if (block.language != null) {
                    CodeBlock(block.text, block.language)
                } else if (block.text.isNotBlank()) {
                    val annotated = remember(block.text, palette) {
                        buildAnnotatedString {
                            block.text.lineSequence().forEachIndexed { index, raw ->
                                if (index > 0) append('\n')
                                val title = heading.matchEntire(raw)
                                when {
                                    title != null -> withStyle(SpanStyle(
                                        fontSize = when (title.groupValues[1].length) {
                                            1 -> 22.sp
                                            2 -> 19.sp
                                            else -> 16.sp
                                        },
                                        fontWeight = FontWeight.Bold, color = palette.textPrimary,
                                    )) {
                                        appendInline(title.groupValues[2], palette.codeText, palette.inlineCodeBg, palette.markdownLink)
                                    }
                                    raw.startsWith("> ") -> withStyle(SpanStyle(color = palette.textSecondary, fontStyle = FontStyle.Italic)) {
                                        appendInline(raw.removePrefix("> "), palette.codeText, palette.inlineCodeBg, palette.markdownLink)
                                    }
                                    else -> {
                                        val bullet = unorderedItem.find(raw)
                                        val display = if (bullet != null) {
                                            bullet.groupValues[1] + "• " + raw.substring(bullet.range.last + 1)
                                        } else raw
                                        appendInline(display, palette.codeText, palette.inlineCodeBg, palette.markdownLink)
                                    }
                                }
                            }
                        }
                    }
                    Text(annotated, color = palette.textBody, style = MaterialTheme.typography.bodyLarge, lineHeight = 26.sp)
                }
            }
        }
    }
}

private fun AnnotatedString.Builder.appendInline(text: String, code: Color, codeBg: Color, link: Color) {
    var start = 0
    inlineMarkdown.findAll(text).forEach { match ->
        append(text.substring(start, match.range.first))
        val groups = match.groupValues
        when {
            groups[1].isNotEmpty() -> withStyle(SpanStyle(fontFamily = FontFamily.Monospace, fontSize = 13.5.sp, color = code, background = codeBg)) {
                append(groups[1])
            }
            groups[2].isNotEmpty() || groups[3].isNotEmpty() -> withStyle(SpanStyle(fontWeight = FontWeight.Bold)) {
                append(groups[2].ifEmpty { groups[3] })
            }
            groups[4].isNotEmpty() -> withStyle(SpanStyle(fontStyle = FontStyle.Italic)) { append(groups[4]) }
            groups[6].startsWith("https://") || groups[6].startsWith("http://") -> {
                val style = TextLinkStyles(SpanStyle(color = link, textDecoration = TextDecoration.Underline))
                withLink(LinkAnnotation.Url(groups[6], style)) { append(groups[5]) }
            }
            else -> append(groups[5])
        }
        start = match.range.last + 1
    }
    append(text.substring(start))
}

@Composable
internal fun CodeBlock(text: String, language: String = "", modifier: Modifier = Modifier) {
    val palette = LocalTetherPalette.current
    val highlighted = remember(text, language, palette) {
        buildAnnotatedString {
            append(text)
            if (language.isNotBlank()) {
                codeToken.findAll(text).forEach { token ->
                    val style = when {
                        token.groups[1] != null -> SpanStyle(color = Color(0xFFADBDCF))
                        token.groups[3] != null -> SpanStyle(fontWeight = FontWeight.SemiBold)
                        else -> return@forEach
                    }
                    addStyle(style, token.range.first, token.range.last + 1)
                }
            }
        }
    }
    val context = LocalContext.current
    Column(modifier.fillMaxWidth().background(palette.terminalBg, RoundedCornerShape(16.dp)).padding(horizontal = 12.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            PluginIcon(if (language.isBlank()) "square-terminal" else "file-text", palette.terminalText, Modifier.size(16.dp))
            Text(language.ifBlank { "代码" }, Modifier.weight(1f).padding(start = 7.dp), fontFamily = FontFamily.Monospace,
                color = Color(0xFFADBDCF), style = MaterialTheme.typography.labelMedium,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            TouchIconButton(onClick = {
                context.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("代码", text))
            }) {
                PluginIcon("copy", Color(0xFFADBDCF), Modifier.size(20.dp), "复制代码")
            }
        }
        Text(
            highlighted,
            modifier = Modifier.padding(bottom = 12.dp).horizontalScroll(rememberScrollState()),
            color = palette.terminalText,
            fontFamily = FontFamily.Monospace,
            style = MaterialTheme.typography.bodySmall, lineHeight = 20.sp,
            softWrap = false,
        )
    }
}
