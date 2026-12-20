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
import androidx.compose.material3.Badge
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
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
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Immutable
internal class TetherColors(val dark: Boolean) {
    private fun color(light: Long, night: Long) = Color((if (dark) night else light) or 0xFF000000)
    val canvasBg = color(0xFAF9F7, 0x161614)
    val railBg = color(0xF1F1EE, 0x191916)
    val sidebarBg = color(0xF5F5F3, 0x1C1C19)
    val surfaceBg = color(0xFFFFFF, 0x22221F)
    val insetBg = color(0xF3F2EE, 0x2A2A26)
    val hairline = color(0xE5E5E0, 0x2F2F2A)
    val controlBorder = color(0xD4D4CE, 0x3E3E38)
    val textPrimary = color(0x1A1A19, 0xF0EFEA)
    val textBody = color(0x242422, 0xE3E3E0)
    val textSecondary = color(0x63635E, 0xA3A39B)
    val textMuted = color(0x6E6E68, 0x93938B)
    val accent = color(0x235A96, 0x7CA8DA)
    val accentSoft = color(0xEAF1F9, 0x1F2D3E)
    val accentFg = color(0xFFFFFF, 0x11161D)
    val info = color(0x006B83, 0x72D1E8)
    val statusOk = color(0x24734C, 0x6EC295)
    val okSoft = color(0xEBF5EF, 0x182C22)
    val warnSoft = color(0xFBF3EA, 0x2E2417)
    val warnText = color(0x8A561D, 0xE8B26B)
    val statusWarn = warnText
    val pendingBadgeBg = statusWarn
    val pendingBadgeForeground = accentFg
    val statusErr = color(0xC83E3B, 0xF07874)
    val errorSoft = color(0xFCEEEA, 0x341D1C)
    val errorText = color(0x9E2624, 0xF5A3A0)
    val onError = color(0xFFFFFF, 0x161614)
    val codeText = color(0x375D49, 0x9DBEAB)
    val codeBg = insetBg
    val inlineCodeBg = color(0xF0F0EC, 0x242421)
    val runnerCodex = color(0x694BE0, 0xA48BFF)
    val runnerAgy = color(0x0284C7, 0x38BDF8)
    val botAccent = warnText
    val markdownLink = accent

    // 用固定色对保证标签在嵌套面板内也有足够对比度。
    fun softBackground(foreground: Color): Color = when (foreground) {
        statusOk -> okSoft
        warnText -> warnSoft
        errorText, statusErr -> errorSoft
        accent, info -> accentSoft
        else -> insetBg
    }

    fun runnerColor(runnerId: String, brand: RunnerBrand? = null): Color {
        val rgb = if (dark) brand?.accentDark else brand?.accentLight
        if (rgb != null && rgb in 0..0xFFFFFFL) return Color(0xFF000000 or rgb)
        return when (runnerId.lowercase()) {
            "codex" -> runnerCodex
            "agy", "antigravity" -> runnerAgy
            else -> textSecondary
        }
    }
}

// 仅精简显示名称。连接、持久化与删除确认仍使用原始主机信息。
internal fun shortHostName(name: String): String {
    val host = name.trim().removeSuffix(".")
    return if (host.endsWith(".local", ignoreCase = true) && host.length > 6) host.dropLast(6) else host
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
    headlineSmall = TextStyle(fontSize = 24.sp, lineHeight = 32.sp, fontWeight = FontWeight.SemiBold),
    titleLarge = TextStyle(fontSize = 22.sp, lineHeight = 28.sp, fontWeight = FontWeight.SemiBold),
    titleMedium = TextStyle(fontSize = 16.sp, lineHeight = 22.sp, fontWeight = FontWeight.SemiBold),
    titleSmall = TextStyle(fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold),
    bodyLarge = TextStyle(fontSize = 15.sp, lineHeight = 22.sp),
    bodyMedium = TextStyle(fontSize = 14.sp, lineHeight = 20.sp),
    bodySmall = TextStyle(fontSize = 12.sp, lineHeight = 17.sp),
    labelLarge = TextStyle(fontSize = 13.5.sp, lineHeight = 18.sp, fontWeight = FontWeight.Medium),
    labelMedium = TextStyle(fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium),
    labelSmall = TextStyle(fontSize = 11.sp, lineHeight = 15.sp, fontWeight = FontWeight.Medium),
)
private val shapes = Shapes(
    extraSmall = RoundedCornerShape(4.dp),
    small = RoundedCornerShape(8.dp),
    medium = RoundedCornerShape(12.dp),
    large = RoundedCornerShape(16.dp),
    extraLarge = RoundedCornerShape(24.dp),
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
        primaryContainer = palette.accentSoft, onPrimaryContainer = palette.accent,
        inversePrimary = if (dark) lightPalette.accent else darkPalette.accent,
        secondary = palette.accent, onSecondary = palette.accentFg,
        secondaryContainer = palette.accentSoft, onSecondaryContainer = palette.accent,
        tertiary = palette.botAccent, onTertiary = palette.accentFg,
        tertiaryContainer = palette.warnSoft, onTertiaryContainer = palette.warnText,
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
        error = palette.statusErr, onError = palette.onError,
        errorContainer = palette.errorSoft, onErrorContainer = palette.errorText,
    )
    CompositionLocalProvider(
        LocalTetherPalette provides palette,
        LocalTextSelectionColors provides TextSelectionColors(palette.accent, palette.accent.copy(alpha = 0.24f)),
    ) {
        MaterialTheme(colorScheme = colorScheme, typography = typography, shapes = shapes, content = content)
    }
}

@Composable
internal fun RunnerColor(runnerId: String): Color = TetherPalette.runnerColor(runnerId)

@Composable
internal fun RunnerColor(runner: RunnerInfo): Color = TetherPalette.runnerColor(runner.id, runner.brand)

// 内置轮廓取自 tether-core 的 24 × 24 RunnerBrand。其他执行器使用通用终端轮廓。
private val codexGlyph by lazy {
    outlineVector("Codex", "M 16.06 4.97 A 4.45 4.45 0 0 1 20.11 12.00 A 4.45 4.45 0 0 1 16.06 19.03 A 4.45 4.45 0 0 1 7.94 19.03 A 4.45 4.45 0 0 1 3.89 12.00 A 4.45 4.45 0 0 1 7.94 4.97 A 4.45 4.45 0 0 1 16.06 4.97 ZM8.4 9.2 11.1 12l-2.7 2.8M12.9 14.8h3.1")
}
private val agyGlyph by lazy {
    outlineVector("Antigravity", "M12 3.3c2.4 0 3.9 2.9 5.1 7.4 1 3.6 2.1 6.3 3.6 7.9.8.8.2 1.9-.9 1.8-2.2-.2-4.3-2.1-5.8-4.9-.8-1.5-1.4-2.4-2-2.4s-1.2.9-2 2.4c-1.5 2.8-3.6 4.7-5.8 4.9-1.1.1-1.7-1-.9-1.8 1.5-1.6 2.6-4.3 3.6-7.9C8.1 6.2 9.6 3.3 12 3.3z")
}

@Composable
internal fun RunnerGlyph(runner: RunnerInfo, modifier: Modifier = Modifier) {
    RunnerGlyph(runner.id, modifier, RunnerColor(runner))
}

@Composable
internal fun RunnerGlyph(runnerId: String, modifier: Modifier = Modifier, tint: Color = RunnerColor(runnerId)) {
    val glyph = when (runnerId.lowercase()) {
        "codex" -> codexGlyph
        "agy", "antigravity" -> agyGlyph
        else -> pluginVector("square-terminal")
    }
    Icon(glyph, contentDescription = null, modifier.size(20.dp), tint)
}

@Composable
internal fun TouchIconButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    content: @Composable () -> Unit,
) {
    IconButton(onClick = onClick, modifier = modifier.size(48.dp), enabled = enabled, content = content)
}

@Composable
internal fun PendingBadge(count: Int) {
    if (count <= 0) return
    Badge(containerColor = TetherPalette.pendingBadgeBg, contentColor = TetherPalette.pendingBadgeForeground) {
        Text(if (count > 99) "99+" else count.toString())
    }
}

@Composable
internal fun SourceTag(label: String, modifier: Modifier = Modifier) {
    Text(
        label, modifier.background(TetherPalette.warnSoft, RoundedCornerShape(6.dp)).padding(horizontal = 6.dp, vertical = 2.dp),
        color = TetherPalette.botAccent, style = MaterialTheme.typography.labelSmall,
        maxLines = 1, overflow = TextOverflow.Ellipsis,
    )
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
    val palette = TetherPalette
    val foreground = when (color) {
        palette.statusErr -> palette.errorText
        palette.statusOk, palette.statusWarn, palette.accent -> color
        else -> palette.textPrimary
    }
    Row(
        modifier.background(palette.softBackground(foreground), CircleShape)
            .padding(horizontal = 7.dp, vertical = 3.dp),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        StatusDot(color)
        Text(
            label,
            style = MaterialTheme.typography.labelMedium,
            color = foreground,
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
