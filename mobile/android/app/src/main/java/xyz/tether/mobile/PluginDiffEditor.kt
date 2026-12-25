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
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*
import kotlinx.serialization.json.*

import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items

internal data class DiffLine(val sign: Char, val text: String)

internal data class NumberedLine(val diff: DiffLine, val before: Int?, val after: Int?)

internal fun numberedDiff(original: String, modified: String): List<NumberedLine> {
    var before = 0
    var after = 0
    return lineDiff(original, modified).map {
        NumberedLine(it, if (it.sign != '+') ++before else null, if (it.sign != '-') ++after else null)
    }
}

// 保留相同前后缀。大段变更按匹配行定位，避免为整个文件分配平方级矩阵。
internal fun lineDiff(original: String, modified: String): List<DiffLine> = buildList {
    val a = if (original.isEmpty()) emptyList() else original.lines()
    val b = if (modified.isEmpty()) emptyList() else modified.lines()
    var i = 0
    while (i < minOf(a.size,b.size) && a[i] == b[i]) add(DiffLine(' ',a[i++]))
    var j = i
    var end = a.size
    var last = b.size
    while (end > i && last > j && a[end-1] == b[last-1]) { end--; last-- }
    val width = last-j+1
    val offset = i
    val cells = (end-i+1).toLong()*width
    val lcs = if (cells <= 4000000) IntArray(cells.toInt()) else null
    if (lcs != null) for (x in end-1 downTo i) for (y in last-1 downTo j) {
        val pos = (x-offset)*width+y-offset
        lcs[pos] = if (a[x] == b[y]) 1 + lcs[pos+width+1] else maxOf(lcs[pos+width],lcs[pos+1])
    }
    val positions = if (lcs == null) (j until last).groupBy { b[it] } else emptyMap()
    while (i < end && j < last) {
        val pos = (i-offset)*width+j-offset
        if (a[i] == b[j]) {
            add(DiffLine(' ',a[i++])); j++
        } else if (if (lcs == null) (positions[a[i]]?.last() ?: -1) < j else lcs[pos+width] >= lcs[pos+1]) {
            add(DiffLine('-',a[i++]))
        } else add(DiffLine('+',b[j++]))
    }
    while (i < end) add(DiffLine('-',a[i++]))
    while (j < last) add(DiffLine('+',b[j++]))
    while (i < a.size) add(DiffLine(' ',a[i++]))
}

@Composable
internal fun PluginUi.DiffEditor(n: JsonObject, width: Dp) {
    val editorKey = n.str("key",n.str("path"))
    val document = if (n.str("key").isEmpty()) remember(slot) { PluginDocument(n) }
        else host.editors.document(slot.id,n)
    DisposableEffect(this,editorKey) {
        mountedEditors[editorKey] = document
        onDispose { mountedEditors.remove(editorKey) }
    }
    LaunchedEffect(document,n) {
        document.sync(n)?.let { send(document.spec.str("change_action_id"),it) }
    }
    val spec = document.spec
    val path = spec.str("path")
    val content = document.field.text
    val dirty = document.dirty
    key(document,path) {
        var split by remember(n.str("mode")) { mutableStateOf(n.str("mode") == "split") }
        var wrap by remember(n.flag("soft_wrap")) { mutableStateOf(n.flag("soft_wrap")) }
        val canSplit = width >= 600.dp
        val sideBySide = split && canSplit
        val palette = TetherPalette
        val bounds = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp)
        Column(Modifier.widthIn(max = width).fillMaxWidth().heightIn(max = LocalConfiguration.current.screenHeightDp.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                if (dirty) StatusDot(TetherPalette.statusWarn)
                Text(path, maxLines = 1, overflow = TextOverflow.Ellipsis, color = palette.textSecondary,
                    fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.labelMedium)
            }
            Row(Modifier.pluginHorizontalScroll(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (!spec.flag("read_only")) {
                    TextButton({ document.editing = !document.editing }, bounds) { Text(if (document.editing) "预览" else "编辑") }
                    if (spec.containsKey("save_action_id")) Button({
                        document.command("save", ::send)
                    }, bounds, enabled = dirty) { Text("保存") }
                }
                if (!document.editing && canSplit) TextButton({ split = !split }, bounds) { Text(if (split) "统一" else "并排") }
                TextButton({ wrap = !wrap }, bounds) { Text(if (wrap) "取消换行" else "软换行") }
            }
            if (document.editing && !spec.flag("read_only")) OutlinedTextField(document.field,{ next ->
                document.edit(next)?.let { send(document.spec.str("change_action_id"),it) }
            },Modifier.fillMaxSize(), colors = pluginFieldColors(),
                textStyle = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace))
            else {
                val lines by produceState(emptyList<NumberedLine>(),spec.str("original"),content) {
                    delay(100)
                    value = withContext(Dispatchers.Default) { numberedDiff(spec.str("original"),content) }
                }
                LazyColumn(Modifier.fillMaxWidth().background(palette.insetBg, RoundedCornerShape(16.dp))) {
                    items(lines) { row ->
                        val line = row.diff
                        val tint = when (line.sign) {
                            '+' -> palette.statusOk
                            '-' -> palette.errorText
                            else -> palette.textBody
                        }
                        Row(Modifier.fillMaxWidth()) {
                            repeat(if (sideBySide) 2 else 1) { side ->
                                val number = if (sideBySide && side == 0) row.before else row.after
                                val visible = !sideBySide || number != null
                                val background = if (visible && line.sign != ' ') palette.softBackground(tint) else Color.Transparent
                                Row(Modifier.weight(1f).background(background).padding(vertical = 4.dp, horizontal = 6.dp)) {
                                    if (visible) {
                                        val numbers = if (sideBySide) listOf(number) else listOf(row.before, row.after)
                                        for (index in numbers) {
                                            Text(index?.toString().orEmpty(), Modifier.width(40.dp).padding(end = 6.dp),
                                                color = palette.textSecondary, fontFamily = FontFamily.Monospace,
                                                textAlign = TextAlign.End, style = MaterialTheme.typography.bodySmall)
                                        }
                                        Text("${line.sign} ${line.text}",
                                            if (wrap) Modifier else Modifier.pluginHorizontalScroll(),
                                            color = tint, style = MaterialTheme.typography.bodyMedium,
                                            fontFamily = FontFamily.Monospace, softWrap = wrap)
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
