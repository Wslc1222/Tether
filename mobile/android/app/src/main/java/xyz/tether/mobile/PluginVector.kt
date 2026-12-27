package xyz.tether.mobile

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.withTransform
import kotlinx.serialization.json.*

internal fun JsonObject.number(key: String) = (get(key) as? JsonPrimitive)?.floatOrNull?.takeIf(Float::isFinite)

internal fun TetherColors.pluginColor(ref: JsonElement?): Color? {
    if (ref is JsonObject) {
        val hex = ref.str(if (dark) "dark" else "light").removePrefix("#")
        val value = hex.toLongOrNull(16)?.toInt() ?: return null
        // 协议为 RRGGBBAA，Compose 的整数颜色为 AARRGGBB。
        return Color(if (hex.length == 8) value.rotateRight(8) else value or 0xff000000.toInt())
    }
    return when ((ref as? JsonPrimitive)?.contentOrNull) {
        "\$canvas" -> canvasBg
        "\$surface.island", "\$surface.elevated" -> surfaceBg
        "\$surface.inset", "\$surface.soft" -> insetBg
        "\$tint.soft" -> accentSoft
        "\$tint.selected" -> accent.copy(alpha = .18f)
        "\$accent", "\$accent.text" -> accent
        "\$accent.fg" -> accentFg
        "\$border.hairline" -> hairline
        "\$border.highlight" -> controlBorder
        "\$text.primary" -> textPrimary
        "\$text.secondary" -> textSecondary
        "\$status.ok" -> statusOk
        "\$status.warning" -> statusWarn
        "\$status.error" -> statusErr
        else -> null
    }
}

private data class VectorPaint(val path: Path, val fill: Color?, val stroke: Color?, val width: Float, val opacity: Float)

private fun JsonObject.vectorPaint(palette: TetherColors): VectorPaint? {
    val kind = str("kind")
    fun coord(key: String) = number(key) ?: 0f
    val path = Path()
    when (kind) {
        "rect", "round_rect" -> {
            val x = coord("x")
            val y = coord("y")
            val w = coord("width")
            val h = coord("height")
            val rect = Rect(x, y, x + w, y + h)
            if (kind == "rect") path.addRect(rect)
            else path.addRoundRect(RoundRect(rect, CornerRadius(minOf(coord("radius"), w / 2, h / 2))))
        }
        "circle", "arc" -> {
            val bounds = Rect(Offset(coord("cx"), coord("cy")), coord("r"))
            val start = coord("start_deg")
            val sweep = coord("end_deg") - start
            if (kind == "circle" || kotlin.math.abs(sweep) >= 360f) path.addOval(bounds)
            else path.addArc(bounds, start, sweep)
        }
        "line" -> {
            path.moveTo(coord("x1"), coord("y1"))
            path.lineTo(coord("x2"), coord("y2"))
        }
        "polyline", "polygon" -> {
            arr("points").forEachIndexed { index, point ->
                val pair = point.jsonArray
                val x = pair[0].jsonPrimitive.float
                val y = pair[1].jsonPrimitive.float
                if (index == 0) path.moveTo(x, y) else path.lineTo(x, y)
            }
            if (kind == "polygon") path.close()
        }
        else -> return null
    }
    return VectorPaint(path, if (kind == "line") null else palette.pluginColor(get("fill")),
        palette.pluginColor(get("stroke")), number("stroke_width") ?: 1f, number("opacity") ?: 1f)
}

@Composable
internal fun PluginVector(node: JsonObject) {
    val palette = TetherPalette
    val commands = remember(node, palette) { node.nodes("commands").mapNotNull { it.vectorPaint(palette) } }
    val view = remember(node) {
        val box = node.arr("view_box")
        if (box.size == 4) {
            val (x, y, width, height) = box.map { it.jsonPrimitive.float }
            Rect(x, y, x + width, y + height)
        } else Rect(0f, 0f, node.number("width") ?: 0f, node.number("height") ?: 0f)
    }
    Canvas(Modifier.fillMaxSize().clipToBounds()) {
        if (view.isEmpty || size.isEmpty()) return@Canvas
        val factor = minOf(size.width / view.width, size.height / view.height)
        withTransform({
            translate(center.x - view.center.x * factor, center.y - view.center.y * factor)
            scale(factor, factor, Offset.Zero)
        }) {
            for (command in commands) {
                command.fill?.let { drawPath(command.path, it, alpha = command.opacity) }
                if (command.width > 0f) command.stroke?.let {
                    drawPath(command.path, it, alpha = command.opacity, style = Stroke(command.width))
                }
            }
        }
    }
}
