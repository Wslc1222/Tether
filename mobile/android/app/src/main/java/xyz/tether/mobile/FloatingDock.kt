@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
package xyz.tether.mobile

import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.*
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

// 底栏可见高度包含上下各 5dp 内边距和 8dp 外边距。系统安全区由 Scaffold 处理。
private val DockItemHeight = 50.dp
private val DockInnerPadding = 5.dp
private val DockOuterPadding = 8.dp
internal val FloatingDockHeight = DockItemHeight + (DockInnerPadding + DockOuterPadding) * 2
internal val DockHandleHeight = 28.dp
internal val LocalFloatingDockInset = compositionLocalOf { 0.dp }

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
    modifier: Modifier, onNavigate: (TopTab) -> Unit, unpin: (String) -> Unit,
) {
    val palette = TetherPalette
    val items = listOf(TopTab.Chat, TopTab.Inbox) + pins.map { TopTab.PinnedPlugin(it.id) } +
        listOf(TopTab.Plugins, TopTab.Hosts)
    var menu by remember { mutableStateOf<String?>(null) }
    val density = androidx.compose.ui.platform.LocalDensity.current
    val bounds = remember(items, density) { mutableStateMapOf<TopTab, Pair<Dp, Dp>>() }
    val index = items.indexOf(page).takeIf { it >= 0 } ?: items.indexOf(TopTab.Plugins)
    BoxWithConstraints(modifier.padding(horizontal = 13.dp, vertical = DockOuterPadding).fillMaxWidth()
        .shadow(12.dp, CircleShape, ambientColor = Color.Black.copy(0.05f), spotColor = Color.Black.copy(0.07f))
        .clip(CircleShape)
        .background(palette.surfaceBg, CircleShape)
        .border(.75.dp, if (palette.dark) Color.White.copy(.10f) else Color.Black.copy(.06f), CircleShape)
        .padding(DockInnerPadding)) {
        val selected = bounds[items[index]]
        val itemWidth = maxWidth / items.size
        val x by animateDpAsState(selected?.first ?: itemWidth * index, spring(.82f, 420f), label = "位置")
        val width by animateDpAsState(selected?.second ?: itemWidth, spring(.82f, 420f), label = "宽度")
        Box(Modifier.offset(x).size(width.coerceAtLeast(0.dp), DockItemHeight).background(palette.button, CircleShape))
        Row(Modifier.fillMaxWidth()) {
            items.forEachIndexed { i, item ->
                val plugin = pins.find { item == TopTab.PinnedPlugin(it.id) }
                val (icon, title) = when (item) {
                    TopTab.Chat -> "message-square" to "对话"
                    TopTab.Inbox -> "layers" to "待办"
                    TopTab.Plugins -> "blocks" to "插件"
                    TopTab.Hosts -> "server" to "主机"
                    is TopTab.PinnedPlugin -> (plugin?.rail?.str("icon")?.ifBlank { null } ?: plugin?.icon) to
                        plugin?.rail?.str("label").orEmpty().ifBlank { plugin?.name.orEmpty().ifBlank { item.id } }
                }
                val active = index == i
                // 前景色跟随滑动中的胶囊，避免目标图标提前变白。
                val center = bounds[item]?.let { (start, span) -> start + span / 2 } ?: itemWidth * (i + .5f)
                val covered = center >= x && center < x + width
                val color = if (covered) palette.accentFg else palette.textSecondary
                val interaction = remember(item) { MutableInteractionSource() }
                val pressed by interaction.collectIsPressedAsState()
                val scale by animateFloatAsState(
                    if (pressed) 0.94f else 1f, spring(0.8f, 600f), label = "底栏按压",
                )
                val badge = plugin?.railBadge
                val count = badge?.num("count") ?: 0
                // 测量和点击区域保持不变，仅缩放图标与标签，角标独立绘制以免被圆角裁掉。
                Box(Modifier.weight(1f).height(DockItemHeight).onGloballyPositioned {
                    bounds[item] = with(density) { it.positionInParent().x.toDp() to it.size.width.toDp() }
                }) {
                    Column(
                        Modifier.fillMaxSize().semantics {
                            this.selected = active
                            if (item == TopTab.Inbox && pending > 0) stateDescription = "$pending 个会话待处理"
                            if (count > 0) stateDescription = "$count 条未读"
                        }.clip(CircleShape).combinedClickable(
                            interactionSource = interaction,
                            indication = null,
                            onClick = { onNavigate(item) },
                            onLongClick = plugin?.let { p -> { menu = p.id } },
                            onLongClickLabel = if (plugin != null) "取消钉选" else null,
                        ).graphicsLayer {
                            scaleX = scale
                            scaleY = scale
                        },
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(3.dp, Alignment.CenterVertically),
                    ) {
                        PluginIcon(icon, color, Modifier.size(20.dp))
                        BasicText(title, Modifier.padding(horizontal = 7.dp), maxLines = 1,
                            autoSize = TextAutoSize.StepBased(minFontSize = 8.sp, maxFontSize = 10.5.sp, stepSize = .5.sp),
                            style = MaterialTheme.typography.labelSmall.copy(color = color, fontSize = 10.5.sp,
                                lineHeight = 14.sp, fontWeight = if (covered) FontWeight.SemiBold else FontWeight.Medium))
                    }
                    if (count > 0) {
                        val label = if (count > 99) "99+" else count.toString()
                        val badgeWidth = (14 + (label.length - 1) * 4).dp
                        Box(Modifier.align(Alignment.TopCenter).offset(x = 9.dp + badgeWidth / 2, y = 1.dp)
                            .size(badgeWidth, 14.dp).background(palette.statusErr, CircleShape),
                            contentAlignment = Alignment.Center) {
                            BasicText(label, maxLines = 1,
                                autoSize = TextAutoSize.StepBased(7.sp, 9.sp, .5.sp),
                                style = MaterialTheme.typography.labelSmall.copy(color = palette.onError,
                                    fontSize = 9.sp, lineHeight = 11.sp, fontWeight = FontWeight.SemiBold))
                        }
                    } else if (badge?.flag("dot") == true || item == TopTab.Inbox && pending > 0) {
                        Box(Modifier.align(Alignment.TopCenter).offset(x = 12.dp, y = 4.dp)
                            .size(7.dp).background(if (item == TopTab.Inbox) Color(0xFFF59B16)
                                else palette.statusErr, CircleShape))
                    }
                    if (plugin != null) DropdownMenu(menu == plugin.id, { menu = null },
                        shape = RoundedCornerShape(16.dp), containerColor = palette.surfaceBg) {
                        DropdownMenuItem(text = { Text("取消钉选「$title」") },
                            leadingIcon = { PluginIcon("pin-off", palette.textPrimary) },
                            onClick = { menu = null; unpin(plugin.id) })
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PluginDirectory(
    plugins: List<PluginSummary>, actions: PluginActions, pins: List<String>, enabled: Boolean,
    onPin: (List<String>) -> Unit, open: (PluginDrawerEntry) -> Unit,
) {
    val palette = TetherPalette
    Column(Modifier.fillMaxSize().padding(top = 12.dp)) {
        ConversationHeader("插件", null, 0)
        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState())
            .padding(18.dp).padding(bottom = LocalFloatingDockInset.current),
            verticalArrangement = Arrangement.spacedBy(14.dp)) {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("远程插件", style = MaterialTheme.typography.titleLarge)
                Text("底栏已钉选 ${pins.size} / 2 · 长按底栏图标可取消",
                    style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
            }
            if (plugins.isEmpty()) TetherCard {
                Text("主机暂无插件", style = MaterialTheme.typography.bodyMedium, color = palette.textSecondary)
            }
            val groups = plugins.groupBy { if (it.independent) 0 else if (it.enabled && it.headers.isNotEmpty()) 1 else 2 }
            listOf("独立视图", "上下文动作", "停用或无视图").forEachIndexed { index, label ->
                val entries = groups[index] ?: return@forEachIndexed
                if (index != 0) Text(label, Modifier.padding(top = 8.dp), style = MaterialTheme.typography.titleMedium)
                entries.forEachIndexed { position, p ->
                    val headers = if (index == 1) actions.headers(p) else emptyList()
                    val name = p.name.ifBlank { p.id }
                    val detail = when {
                        !p.enabled -> p.errorMessage ?: "已停用"
                        index == 2 -> p.errorMessage ?: "当前插件没有可打开的视图"
                        headers.isEmpty() && index == 1 -> "切换到匹配的会话或工作区后可用"
                        else -> p.description?.takeIf(String::isNotBlank)
                            ?: if (index == 1) "使用当前会话或工作区执行操作" else "在独立视图中打开$name"
                    }
                    val (wash, tint) = when {
                        !p.enabled -> palette.insetBg to palette.textSecondary
                        position % 4 == 0 -> if (palette.dark) Color(0xFF332D53) to Color(0xFFC1B5FF)
                            else Color(0xFFEFEDFF) to Color(0xFF6250DB)
                        position % 4 == 1 -> palette.insetBg to palette.textPrimary
                        position % 4 == 2 -> palette.warnSoft to palette.warnText
                        else -> palette.insetBg to palette.info
                    }
                    TetherCard(radius = 20.dp, padding = PaddingValues(14.dp, 18.dp),
                        onClick = if (enabled && p.independent) ({ open(PluginDrawerEntry(p)) }) else null) {
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                            Box(Modifier.size(44.dp).background(wash, RoundedCornerShape(14.dp)),
                                contentAlignment = Alignment.Center) {
                                PluginIcon(p.rail?.str("icon")?.ifBlank { null } ?: p.icon, tint, Modifier.size(22.dp))
                            }
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(7.dp)) {
                                Text(name, style = MaterialTheme.typography.titleSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                Text(detail, color = palette.textSecondary, style = MaterialTheme.typography.bodySmall,
                                    lineHeight = 18.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
                            }
                            if (p.independent) {
                                val pinned = p.id in pins
                                ActionPill(if (pinned) "已钉选" else "钉底栏", icon = "pin",
                                    background = if (pinned) palette.accentSoft else palette.insetBg,
                                    foreground = if (pinned) palette.accent else palette.textSecondary,
                                    enabled = enabled && (pinned || pins.size < 2)) {
                                    onPin(if (pinned) pins - p.id else pins + p.id)
                                }
                            }
                        }
                        if (headers.isNotEmpty()) FlowRow(Modifier.fillMaxWidth().padding(top = 14.dp),
                            horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            headers.forEach { h ->
                                ActionPill(h.str("label").ifBlank { h.str("id") }, enabled = enabled,
                                    icon = h.str("icon").ifBlank { p.icon ?: "zap" }) { open(PluginDrawerEntry(p, h)) }
                            }
                        }
                    }
                }
            }
        }
    }
}
