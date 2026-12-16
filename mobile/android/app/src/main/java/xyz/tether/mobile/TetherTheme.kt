package xyz.tether.mobile

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.LocalTextSelectionColors
import androidx.compose.foundation.text.selection.TextSelectionColors
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Text
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Immutable
internal class TetherColors(val dark: Boolean) {
    private fun color(light: Long, night: Long) = Color((if (dark) night else light) or 0xFF000000)
    val canvasBg = color(0xFFFFFF, 0x16171B)
    val railBg = color(0xEDF0F3, 0x1C1D22)
    val sidebarBg = color(0xF4F5F7, 0x202126)
    val surfaceBg = color(0xFFFFFF, 0x21232A)
    val insetBg = color(0xEDF0F3, 0x292C34)
    val hairline = color(0xE3E6EC, 0x2D3038)
    val controlBorder = color(0xD4DAE5, 0x3A3E49)
    val textPrimary = color(0x212631, 0xECEEF3)
    val textBody = color(0x212631, 0xE4E7EE)
    val textSecondary = color(0x5D687A, 0x9EA6B5)
    val accent = color(0x4A5DB5, 0xA3AFF2)
    val accentSoft = color(0xE8ECFA, 0x262A3D)
    val accentFg = color(0xFFFFFF, 0x16171B)
    val info = color(0x006B83, 0x72D1E8)
    val statusOk = color(0x24734C, 0x7AC8A0)
    val statusWarn = color(0xD48806, 0xF5B942)
    val pendingBadgeForeground = color(0x212631, 0x16171B)
    val statusErr = color(0xE5484D, 0xFF5C5C)
    val codeText = color(0x1B7A54, 0x7AD1A8)
    val codeBg = color(0xEFF5F2, 0x1D2226)
    val runnerCodex = color(0x694BE0, 0xA48BFF)
    val runnerAgy = color(0x0284C7, 0x38BDF8)
    val botAccent = color(0xD4790A, 0xF5AE52)
    val markdownLink = color(0x3B5BDB, 0x8FA8FF)
}

internal enum class Appearance(val label: String) {
    System("跟随系统"), Dark("深色"), Light("浅色"),
}

private val lightPalette = TetherColors(false)
private val darkPalette = TetherColors(true)
internal val LocalTetherPalette = staticCompositionLocalOf { lightPalette }

internal val TetherPalette: TetherColors
    @Composable get() = LocalTetherPalette.current

private val typography = Typography(
    headlineSmall = TextStyle(fontSize = 25.sp, lineHeight = 32.sp, fontWeight = FontWeight.SemiBold),
    titleLarge = TextStyle(fontSize = 21.sp, lineHeight = 28.sp, fontWeight = FontWeight.SemiBold),
    titleMedium = TextStyle(fontSize = 16.sp, lineHeight = 22.sp, fontWeight = FontWeight.SemiBold),
    titleSmall = TextStyle(fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold),
    bodyLarge = TextStyle(fontSize = 16.sp, lineHeight = 24.sp),
    bodyMedium = TextStyle(fontSize = 14.sp, lineHeight = 21.sp),
    bodySmall = TextStyle(fontSize = 12.sp, lineHeight = 18.sp),
    labelLarge = TextStyle(fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium),
    labelMedium = TextStyle(fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium),
    labelSmall = TextStyle(fontSize = 11.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium),
)
private val shapes = Shapes(
    extraSmall = RoundedCornerShape(6.dp),
    small = RoundedCornerShape(8.dp),
    medium = RoundedCornerShape(12.dp),
    large = RoundedCornerShape(14.dp),
    extraLarge = RoundedCornerShape(22.dp),
)

@Composable
internal fun TetherTheme(appearance: Appearance, content: @Composable () -> Unit) {
    val dark = when (appearance) {
        Appearance.System -> isSystemInDarkTheme()
        Appearance.Dark -> true
        Appearance.Light -> false
    }
    val palette = if (dark) darkPalette else lightPalette
    val base = if (dark) darkColorScheme() else lightColorScheme()
    val colorScheme = base.copy(
        primary = palette.accent, onPrimary = palette.accentFg,
        primaryContainer = palette.accent.copy(alpha = 0.15f), onPrimaryContainer = palette.textPrimary,
        inversePrimary = if (dark) lightPalette.accent else darkPalette.accent,
        secondary = palette.accent, onSecondary = palette.accentFg,
        secondaryContainer = palette.insetBg, onSecondaryContainer = palette.textPrimary,
        tertiary = palette.botAccent, onTertiary = palette.accentFg,
        tertiaryContainer = palette.insetBg, onTertiaryContainer = palette.textPrimary,
        background = palette.canvasBg, onBackground = palette.textPrimary,
        surface = palette.surfaceBg, onSurface = palette.textPrimary,
        surfaceVariant = palette.insetBg, onSurfaceVariant = palette.textSecondary,
        surfaceTint = palette.surfaceBg,
        surfaceContainerLowest = palette.canvasBg, surfaceContainerLow = palette.sidebarBg,
        surfaceContainer = palette.railBg, surfaceContainerHigh = palette.insetBg,
        surfaceContainerHighest = palette.insetBg,
        inverseSurface = if (dark) lightPalette.surfaceBg else darkPalette.surfaceBg,
        inverseOnSurface = if (dark) lightPalette.textPrimary else darkPalette.textPrimary,
        outline = palette.controlBorder, outlineVariant = palette.hairline,
        error = palette.statusErr, onError = Color.White,
        errorContainer = palette.statusErr.copy(alpha = 0.13f), onErrorContainer = palette.textPrimary,
    )
    CompositionLocalProvider(
        LocalTetherPalette provides palette,
        LocalTextSelectionColors provides TextSelectionColors(palette.accent, palette.accent.copy(alpha = 0.24f)),
    ) {
        MaterialTheme(colorScheme = colorScheme, typography = typography, shapes = shapes, content = content)
    }
}

@Composable
internal fun RunnerColor(runnerId: String): Color = when (runnerId.lowercase()) {
    "codex" -> TetherPalette.runnerCodex
    "agy", "antigravity" -> TetherPalette.runnerAgy
    else -> TetherPalette.textSecondary
}

@Composable
internal fun TetherCard(
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    val shape = MaterialTheme.shapes.large
    Column(
        modifier.fillMaxWidth().clip(shape).background(TetherPalette.surfaceBg)
            .border(1.dp, TetherPalette.hairline, shape).padding(14.dp),
        content = content,
    )
}

@Composable
internal fun StatusDot(color: Color, modifier: Modifier = Modifier) {
    Box(modifier.size(7.dp).background(color, CircleShape))
}

@Composable
internal fun StatusPill(label: String, color: Color, modifier: Modifier = Modifier) {
    Row(
        modifier.background(color.copy(alpha = if (TetherPalette.dark) 0.12f else 0.09f), CircleShape)
            .padding(horizontal = 8.dp, vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(5.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        StatusDot(color)
        Text(
            label,
            style = MaterialTheme.typography.labelMedium,
            color = if (TetherPalette.dark) color else TetherPalette.textPrimary,
            maxLines = 1,
        )
    }
}

internal enum class PanelIcon { Mac, Scan, Link }

@Composable
internal fun PanelGlyph(icon: PanelIcon, tint: Color, modifier: Modifier = Modifier) {
    Canvas(modifier.size(24.dp)) {
        val unit = size.minDimension / 24f
        val stroke = 1.65f * unit
        fun point(x: Float, y: Float) = Offset(x * unit, y * unit)
        fun line(x: Float, y: Float, endX: Float, endY: Float) {
            drawLine(tint, point(x, y), point(endX, endY), stroke, StrokeCap.Round)
        }
        when (icon) {
            PanelIcon.Mac -> {
                drawRoundRect(tint, point(2.5f, 3.5f), Size(19f * unit, 13f * unit),
                    CornerRadius(2f * unit), style = Stroke(stroke))
                line(12f, 17f, 12f, 21f)
                line(8f, 21f, 16f, 21f)
            }

            PanelIcon.Scan -> {
                line(3f, 8f, 3f, 3f)
                line(3f, 3f, 8f, 3f)
                line(16f, 3f, 21f, 3f)
                line(21f, 3f, 21f, 8f)
                line(3f, 16f, 3f, 21f)
                line(3f, 21f, 8f, 21f)
                line(16f, 21f, 21f, 21f)
                line(21f, 21f, 21f, 16f)
                line(5f, 12f, 19f, 12f)
            }

            PanelIcon.Link -> {
                drawRoundRect(tint, point(2f, 8.5f), Size(10f * unit, 7f * unit),
                    CornerRadius(3.5f * unit), style = Stroke(stroke))
                drawRoundRect(tint, point(12f, 8.5f), Size(10f * unit, 7f * unit),
                    CornerRadius(3.5f * unit), style = Stroke(stroke))
                line(8f, 12f, 16f, 12f)
            }
        }
    }
}
