package xyz.tether.mobile

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.NavigationRailItemDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Stable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.serialization.json.JsonObject

internal enum class TetherWindowClass(val railWidth: Dp, val readingMaxWidth: Dp) {
    Compact(0.dp, Dp.Infinity),
    Medium(72.dp, 680.dp),
    Expanded(64.dp, 720.dp),
}

internal fun windowClassForWidth(width: Dp): TetherWindowClass = when {
    width < 600.dp -> TetherWindowClass.Compact
    width < 840.dp -> TetherWindowClass.Medium
    else -> TetherWindowClass.Expanded
}

// 宿主提供窗口档位。每个独立槽位只覆盖自己的宽度，不能据此再次切换窗口档位。
internal val LocalWindowClass = compositionLocalOf { TetherWindowClass.Compact }
internal val LocalSlotMaxWidth = compositionLocalOf { Dp.Unspecified }
internal val MIN_MAIN_PANE_WIDTH = 420.dp

internal sealed interface SupportingPaneTarget {
    data object None : SupportingPaneTarget
    data class SessionInspector(val sessionId: String) : SupportingPaneTarget
    data class PluginSlotPane(val slot: PluginSlot) : SupportingPaneTarget
}

/** 按主机和业务焦点持有。只记住被当前面板遮挡的上一项，切换上下文时清空。 */
@Stable
internal class SupportingPaneState {
    var target by mutableStateOf<SupportingPaneTarget>(SupportingPaneTarget.None)
        private set
    private var previous: SupportingPaneTarget = SupportingPaneTarget.None

    fun open(next: SupportingPaneTarget) {
        if (next == SupportingPaneTarget.None) return clear()
        if (next == target) return
        previous = target
        target = next
    }

    fun close(pane: SupportingPaneTarget = target) {
        when (pane) {
            target -> {
                target = previous
                previous = SupportingPaneTarget.None
            }
            previous -> previous = SupportingPaneTarget.None
            else -> Unit
        }
    }

    fun clear() {
        previous = SupportingPaneTarget.None
        target = SupportingPaneTarget.None
    }
}

internal enum class LeftPane { None, Sessions, Plugin }
internal enum class SupportingPanePlacement { None, Docked, Popover, Sheet }

internal data class PaneLayoutSpec(
    val windowClass: TetherWindowClass,
    val dockedLeft: LeftPane,
    val leftWidth: Dp,
    val mainWidth: Dp,
    val rightWidth: Dp,
    val supportingPlacement: SupportingPanePlacement,
) {
    val railWidth: Dp get() = windowClass.railWidth
    val readingWidth: Dp get() = minOf(mainWidth, windowClass.readingMaxWidth)
}

/**
 * availableWidth 是扣除窗口安全区后的宽度。返回值仅计算常驻栏占宽，抽屉、浮层和 Sheet 不占宽。
 * 左栏偏好由调用方持有，临时折叠不回写，右栏关闭或窗口变宽时自动恢复。
 */
internal fun computePaneLayout(
    availableWidth: Dp,
    sessionsVisible: Boolean = true,
    pluginLeftOpen: Boolean = false,
    supportingPane: SupportingPaneTarget = SupportingPaneTarget.None,
    rightPaneWidth: Dp = 360.dp,
    pluginLeftWidth: Dp = 264.dp,
): PaneLayoutSpec {
    val window = windowClassForWidth(availableWidth)
    val expanded = window == TetherWindowClass.Expanded
    val contentWidth = availableWidth - window.railWidth
    val placement = when {
        supportingPane == SupportingPaneTarget.None -> SupportingPanePlacement.None
        (expanded || window == TetherWindowClass.Medium && supportingPane is SupportingPaneTarget.PluginSlotPane) &&
            contentWidth >= rightPaneWidth + MIN_MAIN_PANE_WIDTH -> SupportingPanePlacement.Docked
        window == TetherWindowClass.Medium && supportingPane is SupportingPaneTarget.SessionInspector ->
            SupportingPanePlacement.Popover
        else -> SupportingPanePlacement.Sheet
    }
    val right = if (placement == SupportingPanePlacement.Docked) rightPaneWidth else 0.dp
    val left = when {
        window == TetherWindowClass.Compact -> LeftPane.None
        pluginLeftOpen -> LeftPane.Plugin
        sessionsVisible -> LeftPane.Sessions
        else -> LeftPane.None
    }
    val requestedLeftWidth = when (left) {
        LeftPane.Plugin -> pluginLeftWidth
        LeftPane.Sessions -> 296.dp
        LeftPane.None -> 0.dp
    }
    val fitsLeft = contentWidth - right >= requestedLeftWidth + MIN_MAIN_PANE_WIDTH
    val leftWidth = if (fitsLeft) requestedLeftWidth else 0.dp
    return PaneLayoutSpec(
        windowClass = window,
        dockedLeft = if (fitsLeft) left else LeftPane.None,
        leftWidth = leftWidth,
        mainWidth = contentWidth - right - leftWidth,
        rightWidth = right,
        supportingPlacement = placement,
    )
}

@Composable
internal fun AdaptivePageContainer(
    modifier: Modifier = Modifier,
    maxWidth: Dp = LocalWindowClass.current.readingMaxWidth,
    content: @Composable BoxScope.() -> Unit,
) {
    Box(modifier.fillMaxWidth(), contentAlignment = Alignment.TopCenter) {
        BoxWithConstraints(Modifier.widthIn(max = maxWidth).fillMaxWidth()) {
            CompositionLocalProvider(LocalSlotMaxWidth provides this.maxWidth) { content() }
        }
    }
}

// 抽屉允许上下文动作，常驻导航轨只接收 manifest 声明的 rail 入口。
internal fun railEntries(plugins: List<PluginSummary>): List<Pair<PluginSummary, JsonObject>> =
    plugins.mapNotNull(PluginActions::railEntry)

@Composable
internal fun TetherNavigationRail(
    page: TopTab,
    plugins: List<PluginSummary>,
    onNavigate: (TopTab) -> Unit,
    onPlugin: (PluginDrawerEntry) -> Unit,
    modifier: Modifier = Modifier,
    activePluginId: String? = null,
    pendingCount: Int = 0,
    pluginsEnabled: Boolean = true,
    windowClass: TetherWindowClass = LocalWindowClass.current,
) {
    if (windowClass == TetherWindowClass.Compact) return
    val palette = TetherPalette
    val command = page == TopTab.Chat
    NavigationRail(
        modifier = modifier.width(windowClass.railWidth),
        containerColor = palette.railBg,
        windowInsets = WindowInsets(0),
    ) {
        BoxWithConstraints(Modifier.fillMaxSize()) {
            Column(
                Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).heightIn(min = maxHeight),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                RailItem("对话", command && activePluginId == null, { onNavigate(TopTab.Chat) }) {
                    BadgedBox(badge = { PendingBadge(pendingCount) }) {
                        PluginIcon("message-square", LocalContentColor.current, Modifier.size(24.dp))
                    }
                }
                RailItem("待办", page == TopTab.Inbox, { onNavigate(TopTab.Inbox) }) {
                    BadgedBox(badge = { PendingBadge(pendingCount) }) {
                        PluginIcon("inbox", LocalContentColor.current, Modifier.size(24.dp))
                    }
                }
                RailItem("插件", page == TopTab.Plugins, { onNavigate(TopTab.Plugins) }) {
                    PluginIcon("blocks", LocalContentColor.current, Modifier.size(24.dp))
                }
                for ((plugin, rail) in railEntries(plugins)) {
                    RailItem(
                        label = rail.str("label").ifBlank { plugin.name.ifBlank { plugin.id } },
                        selected = activePluginId == plugin.id,
                        onClick = { onPlugin(PluginDrawerEntry(plugin)) },
                        enabled = pluginsEnabled,
                    ) {
                        BadgedBox(badge = { PluginBadge(plugin.railBadge) }) {
                            PluginIcon(rail.str("icon").ifBlank { plugin.icon }, LocalContentColor.current, Modifier.size(24.dp))
                        }
                    }
                }
                Spacer(Modifier.weight(1f))
                RailItem("主机", page == TopTab.Hosts, { onNavigate(TopTab.Hosts) }) {
                    PanelGlyph(PanelIcon.Mac, LocalContentColor.current)
                }
            }
        }
    }
}

@Composable
private fun RailItem(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
    enabled: Boolean = true,
    icon: @Composable () -> Unit,
) {
    NavigationRailItem(
        selected = selected,
        onClick = onClick,
        icon = icon,
        modifier = Modifier.fillMaxWidth().heightIn(min = 64.dp),
        enabled = enabled,
        colors = NavigationRailItemDefaults.colors(
            indicatorColor = TetherPalette.button,
            selectedIconColor = TetherPalette.accentFg,
            selectedTextColor = TetherPalette.button,
            unselectedIconColor = TetherPalette.textSecondary,
            unselectedTextColor = TetherPalette.textSecondary,
            disabledIconColor = TetherPalette.textMuted,
            disabledTextColor = TetherPalette.textMuted,
        ),
        label = { Text(label, maxLines = 2, overflow = TextOverflow.Ellipsis) },
    )
}
