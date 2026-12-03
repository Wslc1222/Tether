package xyz.tether.mobile

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Build
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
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
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import java.text.DateFormat
import java.util.Date

private data class TimelineEntry(val event: SessionEvent, val mergedText: String? = null)

@Composable
internal fun SessionTimeline(
    window: TimelineWindow?,
    listState: LazyListState,
    runnerId: String,
    loading: Boolean,
    connected: Boolean,
    error: String?,
    onOlder: () -> Unit,
    onLatest: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val palette = LocalTetherPalette.current
    val events = window?.events.orEmpty()
    val entries = remember(events) {
        buildList {
            var index = 0
            while (index < events.size) {
                val event = events[index]
                when (event.kind) {
                    is SessionEventKind.AssistantDelta, is SessionEventKind.ThoughtDelta -> {
                        val combined = buildString {
                            do {
                                when (val kind = events[index].kind) {
                                    is SessionEventKind.AssistantDelta -> append(kind.text)
                                    is SessionEventKind.ThoughtDelta -> append(kind.text)
                                    else -> Unit
                                }
                                index++
                            } while (
                                index < events.size && events[index].requestId == event.requestId &&
                                events[index].kind::class == event.kind::class
                            )
                        }
                        if (combined.isNotBlank()) add(TimelineEntry(event, combined))
                    }
                    is SessionEventKind.Completed -> {
                        val previous = lastOrNull()
                        val summary = event.kind.summary.takeUnless {
                            previous != null && previous.event.requestId == event.requestId &&
                                previous.mergedText?.trim() == it.trim()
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
    }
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
                    if (connected && error != null) TextButton(onClick = onLatest) { Text("重试") }
                }
            }
        }
        return
    }
    LazyColumn(
        modifier = modifier.fillMaxWidth(),
        state = listState,
        reverseLayout = true,
        contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(11.dp),
    ) {
        if (window?.hasNewer == true) {
            item(key = "timeline-latest") {
                Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                    TextButton(enabled = connected && !loading, onClick = onLatest) { Text("回到最新") }
                }
            }
        }
        items(entries.asReversed(), key = { it.event.id }) { entry ->
            TimelineEntryRow(entry, runnerId)
        }
        if (window?.hasOlder == true || error != null) {
            item(key = "timeline-older") {
                Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                    if (error != null) Text(error, style = MaterialTheme.typography.labelSmall, color = palette.statusErr)
                    if (window?.hasOlder == true) {
                        TextButton(onClick = onOlder, enabled = connected && !loading) {
                            Text(if (loading) "正在加载…" else "加载更早记录")
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun TimelineEntryRow(entry: TimelineEntry, runnerId: String) {
    val palette = LocalTetherPalette.current
    val event = entry.event
    when (val kind = event.kind) {
        is SessionEventKind.Prompt -> {
            val source = kind.sender.ifBlank { "你" }
            val local = source.lowercase() in listOf("你", "手机", "本地", "local", "user", "android") ||
                source.startsWith("plugin:mobile-bridge")
            val color = if (local) palette.accent else palette.brainAccent
            val time = remember(event.timestampMs) {
                DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(event.timestampMs))
            }
            TetherCard(Modifier.fillMaxWidth()) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(7.dp),
                ) {
                    Canvas(Modifier.size(6.dp)) { drawCircle(color) }
                    Text(
                        if (local) "你" else source,
                        style = MaterialTheme.typography.labelMedium,
                        color = palette.textPrimary,
                        modifier = Modifier.weight(1f),
                    )
                    Text(time, style = MaterialTheme.typography.labelSmall, color = palette.textSecondary)
                }
                if (kind.text.isNotBlank()) {
                    SelectionContainer(Modifier.padding(top = 7.dp)) {
                        Text(kind.text, color = palette.textBody, style = MaterialTheme.typography.bodyMedium)
                    }
                }
                kind.images.forEach { image ->
                    Row(
                        Modifier.padding(top = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        ScreenshotIcon("截图")
                        Text(
                            image.name ?: image.path.substringAfterLast('/'),
                            color = palette.textSecondary,
                            style = MaterialTheme.typography.labelMedium,
                        )
                    }
                }
            }
        }
        is SessionEventKind.ThoughtDelta -> {
            TimelineDisclosure("思考摘要", color = palette.textSecondary) {
                MarkdownText(entry.mergedText.orEmpty())
            }
        }
        is SessionEventKind.AssistantDelta -> {
            Box(Modifier.fillMaxWidth().padding(horizontal = 2.dp)) {
                MarkdownText(entry.mergedText.orEmpty())
            }
        }
        is SessionEventKind.ToolCall -> {
            Row(
                Modifier.fillMaxWidth().background(palette.sidebarBg, RoundedCornerShape(9.dp))
                    .padding(horizontal = 10.dp, vertical = 8.dp),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(9.dp),
            ) {
                val tint = when (kind.ok) {
                    true -> palette.statusOk
                    false -> palette.statusErr
                    null -> RunnerColor(runnerId)
                }
                Icon(
                    if (kind.ok == true) Icons.Filled.Check else Icons.Filled.Build,
                    contentDescription = when (kind.ok) {
                        true -> "工具执行成功"
                        false -> "工具执行失败"
                        null -> "工具调用"
                    },
                    tint = tint,
                    modifier = Modifier.size(16.dp),
                )
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(kind.toolName, color = palette.textPrimary, style = MaterialTheme.typography.labelMedium)
                    if (kind.summary.isNotBlank()) {
                        SelectionContainer {
                            Text(kind.summary, color = palette.textSecondary, style = MaterialTheme.typography.bodySmall)
                        }
                    }
                }
            }
        }
        is SessionEventKind.Completed -> {
            Column(
                Modifier.fillMaxWidth().padding(horizontal = 2.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                entry.mergedText?.takeIf { it.isNotBlank() }?.let { MarkdownText(it) }
                if (kind.changedFiles.isEmpty()) {
                    Text("已完成", color = palette.statusOk, style = MaterialTheme.typography.labelMedium)
                } else {
                    TimelineDisclosure("已完成 · ${kind.changedFiles.size} 个变更文件", palette.statusOk) {
                        SelectionContainer {
                            Text(
                                kind.changedFiles.joinToString("\n"),
                                fontFamily = FontFamily.Monospace,
                                style = MaterialTheme.typography.bodySmall,
                                color = palette.textSecondary,
                            )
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
private fun TimelineDisclosure(
    label: String,
    color: Color,
    content: @Composable () -> Unit,
) {
    val palette = LocalTetherPalette.current
    var expanded by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth().background(palette.sidebarBg, RoundedCornerShape(9.dp))) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(role = Role.Button) { expanded = !expanded }
                .semantics { stateDescription = if (expanded) "已展开" else "已折叠" }
                .padding(horizontal = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(label, style = MaterialTheme.typography.labelMedium, color = color)
            Icon(
                if (expanded) Icons.Filled.KeyboardArrowUp else Icons.Filled.KeyboardArrowDown,
                contentDescription = null,
                tint = color,
                modifier = Modifier.size(19.dp),
            )
        }
        if (expanded) {
            Column(Modifier.padding(start = 10.dp, end = 10.dp, bottom = 10.dp)) { content() }
        }
    }
}

private data class MarkdownBlock(val text: String, val language: String? = null)

private val blockFence = Regex("""^\s*(`{3,}|~{3,})\s*(.*)$""")
private val heading = Regex("""^(#{1,6})\s+(.+)$""")
private val unorderedItem = Regex("""^(\s*)[-*+]\s+""")
private val inlineMarkdown = Regex("""`([^`\n]+)`|\*\*([^*\n]+)\*\*|__([^_\n]+)__|(?<!\*)\*([^*\n]+)\*|\[([^\]\n]+)]\(([^\s)]+)\)""")

@Composable
private fun MarkdownText(text: String) {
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
                                    title != null -> withStyle(SpanStyle(fontWeight = FontWeight.Bold, color = palette.textPrimary)) {
                                        appendInline(title.groupValues[2], palette.codeText, palette.codeBg, palette.accent)
                                    }
                                    raw.startsWith("> ") -> withStyle(SpanStyle(color = palette.textSecondary, fontStyle = FontStyle.Italic)) {
                                        appendInline(raw.removePrefix("> "), palette.codeText, palette.codeBg, palette.accent)
                                    }
                                    else -> {
                                        val bullet = unorderedItem.find(raw)
                                        val display = if (bullet != null) {
                                            bullet.groupValues[1] + "• " + raw.substring(bullet.range.last + 1)
                                        } else raw
                                        appendInline(display, palette.codeText, palette.codeBg, palette.accent)
                                    }
                                }
                            }
                        }
                    }
                    Text(annotated, color = palette.textBody, style = MaterialTheme.typography.bodyMedium)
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
            groups[1].isNotEmpty() -> withStyle(SpanStyle(fontFamily = FontFamily.Monospace, color = code, background = codeBg)) {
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
    Column(modifier.fillMaxWidth().background(palette.codeBg, RoundedCornerShape(8.dp)).padding(10.dp)) {
        if (language.isNotBlank()) {
            Text(
                language,
                color = palette.textSecondary,
                style = MaterialTheme.typography.labelSmall,
                modifier = Modifier.padding(bottom = 5.dp),
            )
        }
        Text(
            text,
            modifier = Modifier.horizontalScroll(rememberScrollState()),
            color = palette.codeText,
            fontFamily = FontFamily.Monospace,
            style = MaterialTheme.typography.bodySmall,
            softWrap = false,
        )
    }
}
