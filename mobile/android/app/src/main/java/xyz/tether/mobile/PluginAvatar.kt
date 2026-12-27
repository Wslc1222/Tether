package xyz.tether.mobile

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull
import kotlin.math.roundToInt

// 与桌面共用 UTF-8 FNV-1a 和 Mulberry32，所有中间值按无符号 32 位回绕。
internal fun avatarHash(seed: String): UInt =
    seed.encodeToByteArray().fold(0x811c9dc5u) { h, byte -> (h xor byte.toUByte().toUInt()) * 0x01000193u }

internal class AvatarRandom(seed: String) {
    private var h = avatarHash(seed)

    fun next(): UInt {
        h += 0x6d2b79f5u
        var t = (h xor (h shr 15)) * (h or 1u)
        t = t xor (t + (t xor (t shr 7)) * (t or 61u))
        return t xor (t shr 14)
    }

    fun pick(count: Int) = ((next().toLong() * count) ushr 32).toInt()
}

private val portraits = listOf(
    0xb9afff to 0x8877ee, 0xffbc90 to 0xff855e, 0x85dfc7 to 0x3ebca5,
    0xffacc8 to 0xf771a3, 0xffda78 to 0xf5a93b, 0x99caff to 0x5c99ee,
    0xbfdf88 to 0x8fc053, 0xffa99d to 0xfa736a, 0x8bdce8 to 0x42b6ce,
    0xe6b0f4 to 0xc87ee0, 0xc1caff to 0x8698f6, 0xf6c9a8 to 0xda937e,
)
private val bauhaus = listOf(
    listOf(0x484ac7, 0xff9c69, 0xffda84, 0x242546),
    listOf(0x126d66, 0xffc451, 0xff917b, 0x143744),
    listOf(0xe76449, 0x112c50, 0x89c5fa, 0xffc449),
    listOf(0x8b65cb, 0xf9afc6, 0xf29445, 0x342443),
    listOf(0x1143a2, 0x54c7bb, 0xfec25d, 0x163357),
    listOf(0x262342, 0xef6d92, 0xb79def, 0x466edb),
)

internal sealed interface AvatarArt {
    data class Face(
        val base: Int, val accent: Int, val decor: Int, val angle: Int, val shift: Int,
        val gap: Int, val eye: Int, val wink: Boolean, val mouth: Int, val blush: Boolean,
    ) : AvatarArt
    data class Tile(val quarterTurns: Int, val shape: Int)
    data class Bauhaus(val colors: List<Int>, val tiles: List<Tile>) : AvatarArt
    data class Pixel(val base: Int, val cells: List<Int>) : AvatarArt
}

internal fun avatarArt(seed: String, variant: String): AvatarArt = with(AvatarRandom(seed)) {
    // 三种风格均先取一次基础色。每个象限按旋转、图形的顺序各取一次。
    val (base, accent) = portraits[pick(12)]
    when (variant) {
        "bauhaus" -> AvatarArt.Bauhaus(bauhaus[pick(6)], List(4) { AvatarArt.Tile(pick(4), pick(6)) })
        "pixel" -> AvatarArt.Pixel(base, List(15) { pick(10) })
        else -> AvatarArt.Face(base, accent, pick(8), pick(23) - 11, pick(7) - 3, 10 + pick(5),
            pick(7), pick(6) == 0, pick(6), pick(3) == 0)
    }
}

internal fun avatarRadius(size: Int) = when (size) {
    18 -> 5
    22 -> 6
    28 -> 8
    34 -> 10
    44 -> 12
    64 -> 16
    else -> (size * .26).roundToInt()
}

internal fun avatarSize(size: String, header: Boolean) = when (size) {
    "xs" -> if (header) 18 else 22
    "sm" -> 28
    "md" -> 48
    "lg" -> 80
    else -> size.toIntOrNull()?.coerceIn(18, 96) ?: 28
}

@Composable
internal fun PluginUi.PluginAvatar(
    node: JsonObject, name: String, size: Int, tint: Color, prefix: String = "", defaultShape: String = "circle",
) {
    val src = node.str(prefix + "src")
    val seed = (node[prefix + "seed"] as? JsonPrimitive)?.contentOrNull
    val variant = node.str(prefix + "variant")
    val icon = node.str("icon")
    val shape = if (node.str(prefix + "shape", defaultShape) == "squircle") RoundedCornerShape(avatarRadius(size).dp)
        else CircleShape
    val palette = TetherPalette
    val border = if (node.flag("overlap")) Modifier.border(1.5.dp, palette.surfaceBg, shape) else Modifier
    val background = if (node.str("tone").isNotBlank() || node.str("avatar_tone").isNotBlank())
        tint.copy(alpha = .18f) else palette.softBackground(tint)
    Box(Modifier.size(size.dp).clip(shape).background(palette.surfaceBg)
        .background(background).then(border), contentAlignment = Alignment.Center) {
        val bitmap = if (src.isBlank()) null else {
            val imageKey = PluginImageKey(slot.id, host.workspaceId, src)
            val lifecycle = LocalLifecycleOwner.current.lifecycle
            key(imageKey) {
                produceState(host.images.current(imageKey), lifecycle) {
                    lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
                        host.localImage(imageKey).collect { value = it }
                    }
                }.value
            }
        }
        when {
            bitmap != null -> Image(bitmap.asImageBitmap(), null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
            seed != null -> {
                val art = remember(seed, variant) { avatarArt(seed, variant) }
                Canvas(Modifier.fillMaxSize()) {
                    val factor = this.size.minDimension / 64f
                    withTransform({
                        translate(center.x - 32f * factor, center.y - 32f * factor)
                        scale(factor, factor, Offset.Zero)
                    }) { drawAvatar(art) }
                }
            }
            hasPluginIcon(icon) -> PluginIcon(icon, tint, Modifier.size((size * .7f).dp))
            else -> Text(if (name.isEmpty()) "" else name.substring(0, name.offsetByCodePoints(0, 1)),
                color = tint, style = MaterialTheme.typography.labelSmall, maxLines = 1)
        }
    }
}

// 仅解析内置常量路径，保留原型的弧线方向和端点。外部插件不能传入路径字符串。
private object PortraitPaths {
    private fun path(data: String) = PathParser().parsePathString(data).toPath()
    val quarter = path("M0 0H32A32 32 0 0 1 0 32Z")
    val upper = path("M0 0H32V32Z")
    val lower = path("M0 0V32H32Z")
    val half = path("M16 0A16 16 0 0 1 16 32Z")
    val band = path("M0 32A32 32 0 0 1 32 0V14A18 18 0 0 0 14 32Z")
    val fringe = path("M0 0H64V12L44 22L31 10L19 21L0 13Z")
    val corners = path("M0 0H44L0 25ZM64 64H21L64 41Z")
    val happyEye = path("M-5 1A5 5 0 0 1 5 1")
    val closedEye = path("M-5 0H5")
    val angularEye = path("M-4 -4L4 0L-4 4")
    val mouths = listOf(
        path("M24 43A9 9 0 0 0 40 43"), path("M28 45H36"), path("M23 42H41A9 9 0 0 1 23 42Z"),
        Path().apply { addOval(Rect(Offset(32f, 45f), 4.5f)) },
        path("M26 46A9 9 0 0 0 38 42"), path("M24 43a4 4 0 0 0 8 0a4 4 0 0 0 8 0"),
    )
}

// 每行从左到右为 a、b 和 d、c，配色取色盘上相隔两位的颜色。
private val tileIndices = intArrayOf(0, 1, 3, 2)
private val ink = Color(0xff242039)
private val line = Stroke(width = 4f, cap = StrokeCap.Round)
private fun rgb(value: Int) = Color(value or 0xff000000.toInt())

private fun DrawScope.drawAvatar(art: AvatarArt) {
    when (art) {
        is AvatarArt.Pixel -> {
            drawRect(rgb(art.base), size = Size(64f, 64f))
            art.cells.forEachIndexed { i, v ->
                if (v >= 4) {
                    val x = i % 3
                    val y = 7f + i / 3 * 10
                    val color = if (v == 9) Color.White else ink
                    drawRoundRect(color, Offset(7f + x * 10, y), Size(10f, 10f), CornerRadius(2f))
                    if (x != 2) drawRoundRect(color, Offset(47f - x * 10, y), Size(10f, 10f), CornerRadius(2f))
                }
            }
        }
        is AvatarArt.Bauhaus -> {
            drawRect(Color(0xfffff1d8), size = Size(64f, 64f))
            art.tiles.forEachIndexed { i, tile ->
                val index = tileIndices[i]
                val color = rgb(art.colors[index])
                val other = rgb(art.colors[(index + 2) % 4])
                withTransform({
                    translate(i % 2 * 32f, i / 2 * 32f)
                    rotate(tile.quarterTurns * 90f, Offset(16f, 16f))
                }) {
                    when (tile.shape) {
                        0 -> drawPath(PortraitPaths.quarter, color)
                        1 -> {
                            drawRect(color, size = Size(32f, 32f))
                            drawCircle(other, 10f, Offset(16f, 16f))
                        }
                        2 -> drawCircle(color, 16f, Offset(16f, 16f))
                        3 -> {
                            drawPath(PortraitPaths.upper, color)
                            drawPath(PortraitPaths.lower, other)
                        }
                        4 -> {
                            drawRect(color, size = Size(16f, 32f))
                            drawPath(PortraitPaths.half, other)
                        }
                        5 -> {
                            drawRect(color, size = Size(32f, 32f))
                            drawPath(PortraitPaths.band, other)
                        }
                    }
                }
            }
        }
        is AvatarArt.Face -> {
            drawRect(rgb(art.base), size = Size(64f, 64f))
            val accent = rgb(art.accent)
            when (art.decor) {
                0 -> {
                    drawCircle(accent, 21f, Offset(6f, 2f))
                    drawCircle(accent, 19f, Offset(59f, 65f))
                }
                1 -> drawPath(PortraitPaths.fringe, accent)
                2 -> {
                    drawCircle(accent, 14f, Offset(17f, 5f))
                    drawCircle(accent, 17f, Offset(43f, 0f))
                    drawCircle(accent, 14f, Offset(64f, 8f))
                }
                3 -> drawPath(PortraitPaths.corners, accent)
                4 -> drawCircle(accent, 39f, Offset(32f, 57f))
                5 -> {
                    drawRect(accent, size = Size(64f, 13f))
                    drawCircle(Color(0xfffff7df), 6f, Offset(52f, 13f))
                }
                6 -> {
                    drawCircle(accent, 12f, Offset(7f, 7f))
                    drawCircle(accent, 12f, Offset(57f, 7f))
                }
                7 -> drawCircle(accent, 24f, Offset(60f, 6f))
            }
            withTransform({
                translate(art.shift.toFloat(), 0f)
                rotate(art.angle.toFloat(), Offset(32f, 32f))
            }) {
                repeat(2) { eye ->
                    val right = eye == 1
                    withTransform({
                        translate(if (right) 32f + art.gap else 32f - art.gap, 31f)
                        if (right) scale(-1f, 1f, Offset.Zero)
                    }) {
                        when (if (right && art.wink) 3 else art.eye) {
                            0 -> drawRoundRect(ink, Offset(-3.5f, -6f), Size(7f, 12f), CornerRadius(3.5f))
                            1 -> drawCircle(ink, 4.5f, Offset.Zero)
                            2 -> drawPath(PortraitPaths.happyEye, ink, style = line)
                            3 -> drawPath(PortraitPaths.closedEye, ink, style = line)
                            4 -> {
                                drawCircle(Color.White, 8f, Offset.Zero)
                                drawCircle(ink, 4.5f, Offset(2f, 1f))
                            }
                            5 -> {
                                drawCircle(ink, 6f, Offset.Zero)
                                drawCircle(Color.White, 2f, Offset(-2f, -2f))
                            }
                            6 -> drawPath(PortraitPaths.angularEye, ink, style = line)
                        }
                    }
                }
                val mouth = PortraitPaths.mouths[art.mouth]
                when (art.mouth) {
                    2, 3 -> drawPath(mouth, ink)
                    5 -> drawPath(mouth, ink, style = Stroke(3f, cap = StrokeCap.Round))
                    else -> drawPath(mouth, ink, style = line)
                }
                if (art.blush) {
                    drawCircle(Color(0xffff8881), 4f, Offset(11f, 41f))
                    drawCircle(Color(0xffff8881), 4f, Offset(53f, 41f))
                }
            }
        }
    }
}
