@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
package xyz.tether.mobile

import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.*
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlin.math.abs

internal enum class DrawerMode { Sessions, Inbox, Plugin, None }

internal fun drawerMode(page: TopTab, active: PluginSummary?): DrawerMode = when {
    active?.sidebarMode == "plugin" && "left_sidebar" in active.slots -> DrawerMode.Plugin
    active != null -> if (active.sidebarMode == "sessions") DrawerMode.Sessions else DrawerMode.None
    page == TopTab.Chat -> DrawerMode.Sessions
    page == TopTab.Inbox -> DrawerMode.Inbox
    else -> DrawerMode.None
}

// 只在越过横向阈值后消费，保留纵向滚动、点击及子项内部的横向操作。
@Composable
internal fun Modifier.horizontalAction(key: Any, action: (Float) -> Unit): Modifier {
    val latest by rememberUpdatedState(action)
    return pointerInput(key) {
        awaitEachGesture {
            val down = awaitFirstDown(false)
            if (down.position.x < 24.dp.toPx()) return@awaitEachGesture
            val drag = awaitHorizontalTouchSlopOrCancellation(down.id) { change, _ -> change.consume() }
                ?: return@awaitEachGesture
            var distance = drag.position.x - down.position.x
            if (horizontalDrag(drag.id) {
                distance = it.position.x - down.position.x
                it.consume()
            } && abs(distance) >= 52.dp.toPx()) latest(distance)
        }
    }
}

internal fun safeDrawerProgress(progress: Float) = progress.coerceIn(0f, 1f)

internal enum class DrawerDrag { Wait, Ignore, Claim }

internal fun drawerDragStart(
    open: Boolean, startX: Dp, delta: Offset, slop: Float, consumed: Boolean,
): DrawerDrag = when {
    consumed || (!open && startX < 24.dp) -> DrawerDrag.Ignore
    abs(delta.y) > slop && abs(delta.y) >= abs(delta.x) -> DrawerDrag.Ignore
    abs(delta.x) <= slop -> DrawerDrag.Wait
    open == (delta.x > 0f) -> DrawerDrag.Ignore
    else -> DrawerDrag.Claim
}

internal fun drawerGestureToggles(open: Boolean, fraction: Float): Boolean =
    if (open) fraction <= .72f else fraction > .24f

@Composable
internal fun ParallaxContextDrawer(
    width: Dp, enabled: Boolean, open: Boolean, onToggle: () -> Unit,
    drawer: @Composable () -> Unit, content: @Composable () -> Unit,
) {
    val pixels = with(LocalDensity.current) { width.toPx() }
    var drag by remember(open, enabled, width) { mutableStateOf<Float?>(null) }
    val animated by animateFloatAsState(
        drag ?: if (open) 1f else 0f,
        spring(dampingRatio = Spring.DampingRatioNoBouncy, stiffness = 520f),
        label = "抽屉",
    )
    val safeProgress = safeDrawerProgress(if (enabled) drag ?: animated else 0f)
    val change by rememberUpdatedState(onToggle)
    Box(Modifier.fillMaxSize().pointerInput(enabled, open, pixels) {
        if (!enabled || pixels <= 0f) return@pointerInput
        awaitEachGesture {
            // Main 从子到父派发。子项可消费按下事件，只有未被消费的横向移动才能启动抽屉。
            val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Main)
            val startX = down.position.x.toDp()
            while (true) {
                val event = awaitPointerEvent(PointerEventPass.Main)
                val point = event.changes.firstOrNull { it.id == down.id } ?: break
                if (!point.pressed) {
                    drag?.let { fraction ->
                        if (!point.isConsumed && drawerGestureToggles(open, fraction)) change()
                    }
                    break
                }
                val delta = point.position - down.position
                if (drag == null) {
                    when (drawerDragStart(open, startX, delta, viewConfiguration.touchSlop, point.isConsumed)) {
                        DrawerDrag.Ignore -> break
                        DrawerDrag.Wait -> continue
                        DrawerDrag.Claim -> Unit
                    }
                } else if (point.isConsumed) break
                point.consume()
                drag = safeDrawerProgress((if (open) 1f else 0f) + delta.x / pixels)
            }
            drag = null
        }
    }) {
        if (enabled && (open || safeProgress > 0f))
            Box(Modifier.width(width).fillMaxHeight().graphicsLayer { translationX = (safeProgress - 1) * pixels * .24f }
                .background(TetherPalette.sidebarBg)) { drawer() }
        Box(Modifier.fillMaxSize().graphicsLayer {
            translationX = pixels * safeProgress
            scaleX = 1 - safeProgress * .05f
            scaleY = scaleX
            shape = RoundedCornerShape((24.dp * safeProgress).coerceAtLeast(0.dp))
            clip = safeProgress > 0f
        }.background(TetherPalette.canvasBg)) {
            content()
            if (safeProgress > 0f) Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = (.28f * safeProgress).coerceIn(0f, 1f)))
                .clickable(interactionSource = null, indication = null, enabled = open, onClickLabel = "关闭抽屉") { onToggle() })
        }
    }
}
