@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
package xyz.tether.mobile

import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

internal sealed interface TopTab : java.io.Serializable {
    data object Chat : TopTab
    data object Inbox : TopTab
    data object Plugins : TopTab
    data object Hosts : TopTab
    data class PinnedPlugin(val id: String) : TopTab
}

internal enum class PluginOrigin { Directory, DockPin, SessionAction, PluginNavigate }

internal fun PluginOrigin.returnTab() = if (this == PluginOrigin.Directory) TopTab.Plugins else TopTab.Chat

internal val PluginSummary.independent: Boolean
    get() = enabled && target in slots && target in listOf("main_view", "command_tab", "popover", "right_panel") &&
        (rail != null || target == "main_view" || headers.isEmpty())

internal fun resolvedPins(saved: List<String>?, plugins: List<PluginSummary>): List<String>? {
    val available = plugins.filter { it.independent }
    if (saved == null) return available.firstOrNull { it.rail != null }?.let { listOf(it.id) }
    return saved.filter { id -> available.any { it.id == id } }.distinct().take(2)
}

@Composable
internal fun FloatingDock(
    page: TopTab, pins: List<PluginSummary>, pending: Int,
    onNavigate: (TopTab) -> Unit, unpin: (String) -> Unit,
) {
    val palette = TetherPalette
    val items = listOf(TopTab.Chat, TopTab.Inbox) + pins.map { TopTab.PinnedPlugin(it.id) } +
        listOf(TopTab.Plugins, TopTab.Hosts)
    var menu by remember { mutableStateOf<String?>(null) }
    val density = androidx.compose.ui.platform.LocalDensity.current
    val bounds = remember { mutableStateMapOf<TopTab, Pair<Dp, Dp>>() }
    val selected = bounds[page] ?: bounds[TopTab.Plugins]
    val x by animateDpAsState(selected?.first ?: 0.dp, spring(.82f, 420f), label = "位置")
    val width by animateDpAsState(selected?.second ?: 0.dp, spring(.82f, 420f), label = "宽度")
    Box(Modifier.padding(horizontal = 10.dp, vertical = 7.dp).shadow(9.dp, CircleShape)
        .background(palette.surfaceBg.copy(.96f)).padding(5.dp)) {
        Box(Modifier.offset(x).size(width.coerceAtLeast(0.dp), 54.dp).background(palette.accentSoft, CircleShape))
        Row(Modifier.fillMaxWidth()) {
            items.forEach { item ->
                val plugin = pins.find { item == TopTab.PinnedPlugin(it.id) }
                val (icon, title) = when (item) {
                    TopTab.Chat -> "message-square" to "对话"
                    TopTab.Inbox -> "inbox" to "待办"
                    TopTab.Plugins -> "blocks" to "插件"
                    TopTab.Hosts -> "monitor" to "主机"
                    is TopTab.PinnedPlugin -> (plugin?.rail?.str("icon")?.ifBlank { null } ?: plugin?.icon) to
                        (plugin?.rail?.str("label").orEmpty().ifBlank { plugin?.name.orEmpty().ifBlank { item.id } }.take(5))
                }
                val color = if (page == item) palette.accent else palette.textSecondary
                Column(Modifier.weight(1f).height(54.dp).onGloballyPositioned {
                    bounds[item] = with(density) { it.positionInParent().x.toDp() to it.size.width.toDp() }
                }.clip(CircleShape).semantics { this.selected = page == item }.combinedClickable(
                    onClick = { onNavigate(item) },
                    onLongClick = plugin?.let { p -> { menu = p.id } },
                ), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.Center) {
                    BadgedBox(badge = {
                        if (item == TopTab.Inbox) PendingBadge(pending)
                        plugin?.let { PluginBadge(it.railBadge) }
                    }) { PluginIcon(icon, color, Modifier.size(21.dp)) }
                    Text(title, color = color, style = MaterialTheme.typography.labelSmall,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (plugin != null) DropdownMenu(menu == plugin.id, { menu = null }) {
                        DropdownMenuItem(text = { Text("取消钉选") }, onClick = { menu = null; unpin(plugin.id) })
                    }
                }
            }
        }
    }
}

@Composable
internal fun PluginDirectory(
    plugins: List<PluginSummary>, actions: PluginActions, pins: List<String>, enabled: Boolean,
    onPin: (List<String>) -> Unit, open: (PluginDrawerEntry) -> Unit,
) {
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text("插件", style = MaterialTheme.typography.headlineSmall)
        if (plugins.isEmpty()) Text("主机暂无插件")
        val groups = plugins.groupBy { if (it.independent) 0 else if (it.enabled && it.headers.isNotEmpty()) 1 else 2 }
        listOf("独立视图 · 已钉选 ${pins.size}/2", "上下文动作", "停用或无视图").forEachIndexed { index, label ->
            groups[index]?.let { entries ->
                Text(label, style = MaterialTheme.typography.titleSmall)
                entries.forEach { p ->
                    TetherCard {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            PluginIcon(p.icon, TetherPalette.accent, Modifier.size(24.dp))
                            Text(p.name.ifBlank { p.id }, Modifier.weight(1f).padding(start = 8.dp))
                            if (p.independent) {
                                val pinned = p.id in pins
                                TextButton({ onPin(if (pinned) pins - p.id else pins + p.id) },
                                    enabled = enabled && (pinned || pins.size < 2)) { Text(if (pinned) "取消钉选" else "钉选") }
                                TextButton({ open(PluginDrawerEntry(p)) }, enabled = enabled) { Text("打开") }
                            }
                        }
                        if (index == 1) {
                            val headers = actions.headers(p)
                            if (headers.isEmpty()) Text("请切换到匹配的会话或工作区")
                            headers.forEach { h ->
                                TextButton({ open(PluginDrawerEntry(p, h)) }, enabled = enabled) {
                                    Text(h.str("label").ifBlank { h.str("id") })
                                }
                            }
                        } else if (index == 2) Text(p.errorMessage ?: if (p.enabled) "无独立视图" else "已停用")
                    }
                }
            }
        }
    }
}
