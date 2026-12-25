package xyz.tether.mobile

import androidx.compose.animation.core.*
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.LocalTextSelectionColors
import androidx.compose.foundation.text.selection.TextSelectionColors
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Badge
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Shapes
import androidx.compose.material3.Text
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Immutable
internal class TetherColors(val dark: Boolean) {
    private fun color(light: Long, night: Long) = Color((if (dark) night else light) or 0xFF000000)
    val canvasBg = color(0xF5F6F8, 0x0B0E14)
    val railBg = canvasBg
    val sidebarBg = color(0xFFFFFF, 0x11151D)
    val surfaceBg = color(0xFFFFFF, 0x161B24)
    val insetBg = color(0xEEF0F4, 0x222834)
    val hairline = color(0xE6E9EF, 0x27303F)
    val controlBorder = color(0xD7DBE2, 0x343B48)
    val textPrimary = color(0x101823, 0xF4F7FB)
    val textBody = color(0x101823, 0xF4F7FB)
    val textSecondary = color(0x586578, 0xB4BFD1)
    val textMuted = color(0x586578, 0xA8B7CB)
    val mint = color(0x0D9488, 0x2DD4BF)
    val online = color(0x14B783, 0x2ED9A7)
    val accent = color(0x08746A, 0x5EEAD4)
    val accentSoft = color(0xD8F1ED, 0x143632)
    val button = color(0x121923, 0xF2F6FA)
    val userBubble = color(0x17212F, 0x253347)
    val accentFg = color(0xFFFFFF, 0x0E141C)
    val info = color(0x006B83, 0x72D1E8)
    val statusOk = color(0x24734C, 0x6EC295)
    val okSoft = color(0xEBF5EF, 0x182C22)
    val warnSoft = color(0xF9E8C6, 0x402D17)
    val warnText = color(0xA34B0C, 0xFFD487)
    val statusWarn = warnText
    val pendingBadgeBg = statusWarn
    val pendingBadgeForeground = accentFg
    val statusErr = color(0xBB3044, 0xFF91A1)
    val errorSoft = color(0xFFEAED, 0x43222B)
    val errorText = color(0xBB3044, 0xFF91A1)
    val onError = color(0xFFFFFF, 0x161614)
    val codeText = color(0x18202C, 0xE6ECF5)
    val codeBg = insetBg
    val terminalBg = Color(0xFF11151E)
    val terminalText = Color(0xFFE6ECF5)
    val inlineCodeBg = insetBg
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
        return textSecondary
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
    headlineSmall = TextStyle(fontSize = 25.sp, lineHeight = 32.sp, fontWeight = FontWeight.SemiBold),
    titleLarge = TextStyle(fontSize = 19.sp, lineHeight = 28.sp, fontWeight = FontWeight.SemiBold),
    titleMedium = TextStyle(fontSize = 17.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold),
    titleSmall = TextStyle(fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold),
    bodyLarge = TextStyle(fontSize = 15.sp, lineHeight = 22.sp),
    bodyMedium = TextStyle(fontSize = 14.sp, lineHeight = 20.sp),
    bodySmall = TextStyle(fontSize = 12.sp, lineHeight = 17.sp),
    labelLarge = TextStyle(fontSize = 13.5.sp, lineHeight = 18.sp, fontWeight = FontWeight.Medium),
    labelMedium = TextStyle(fontSize = 12.sp, lineHeight = 18.sp, fontWeight = FontWeight.Medium),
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
        primary = palette.button, onPrimary = palette.accentFg,
        primaryContainer = palette.insetBg, onPrimaryContainer = palette.textPrimary,
        inversePrimary = if (dark) lightPalette.button else darkPalette.button,
        secondary = palette.button, onSecondary = palette.accentFg,
        secondaryContainer = palette.insetBg, onSecondaryContainer = palette.textPrimary,
        tertiary = palette.textSecondary, onTertiary = palette.accentFg,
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
        error = palette.statusErr, onError = palette.onError,
        errorContainer = palette.errorSoft, onErrorContainer = palette.errorText,
    )
    CompositionLocalProvider(
        LocalTetherPalette provides palette,
        LocalTextSelectionColors provides TextSelectionColors(palette.button, palette.button.copy(alpha = 0.16f)),
    ) {
        MaterialTheme(colorScheme = colorScheme, typography = typography, shapes = shapes, content = content)
    }
}

@Composable
internal fun RunnerColor(runnerId: String): Color = TetherPalette.runnerColor(runnerId)

@Composable
internal fun RunnerColor(runner: RunnerInfo): Color = TetherPalette.runnerColor(runner.id, runner.brand)

@Composable
internal fun RunnerGlyph(runner: RunnerInfo, modifier: Modifier = Modifier) {
    RunnerGlyph(runner.id, modifier, RunnerColor(runner))
}

@Composable
internal fun RunnerGlyph(runnerId: String, modifier: Modifier = Modifier, tint: Color = RunnerColor(runnerId)) {
    val glyph = pluginVector("square-terminal")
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
        label, modifier.background(TetherPalette.warnSoft, CircleShape).padding(horizontal = 6.dp, vertical = 2.dp),
        color = TetherPalette.botAccent, style = MaterialTheme.typography.labelSmall,
        maxLines = 1, overflow = TextOverflow.Ellipsis,
    )
}

@Composable
internal fun TetherCard(
    modifier: Modifier = Modifier,
    radius: Dp = 18.dp,
    padding: PaddingValues = PaddingValues(14.dp),
    onClick: (() -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    val shape = RoundedCornerShape(radius)
    val palette = TetherPalette
    Column(
        modifier.fillMaxWidth().shadow(3.dp, shape, clip = false,
            ambientColor = Color.Black.copy(0.05f), spotColor = Color.Black.copy(0.07f))
            .clip(shape).background(palette.surfaceBg).drawBehind {
                if (palette.dark) drawLine(Color.White.copy(.09f), Offset.Zero, Offset(size.width, 0f), 2.dp.toPx())
            }.then(if (onClick != null) Modifier.clickable(role = Role.Button, onClick = onClick) else Modifier)
            .padding(padding),
        content = content,
    )
}

@Composable
internal fun ActionPill(
    label: String,
    modifier: Modifier = Modifier,
    icon: String? = null,
    background: Color = TetherPalette.insetBg,
    foreground: Color = TetherPalette.textPrimary,
    enabled: Boolean = true,
    minHeight: Dp = 36.dp,
    onClick: () -> Unit,
) {
    Row(
        modifier.clip(CircleShape).background(if (enabled) background else TetherPalette.insetBg)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .heightIn(min = minHeight).padding(horizontal = 12.dp, vertical = 5.dp),
        horizontalArrangement = Arrangement.spacedBy(5.dp, Alignment.CenterHorizontally),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val tint = if (enabled) foreground else TetherPalette.textMuted
        if (icon != null) PluginIcon(icon, tint, Modifier.size(16.dp))
        Text(label, color = tint, textAlign = TextAlign.Center, fontWeight = FontWeight.SemiBold,
            style = if (minHeight >= 44.dp) MaterialTheme.typography.labelLarge else MaterialTheme.typography.labelMedium)
    }
}

@Composable
internal fun BreathingDot(color: Color) {
    val pulse = rememberInfiniteTransition(label = "状态点").animateFloat(.55f, 1f,
        infiniteRepeatable(tween(900), RepeatMode.Reverse), label = "呼吸")
    StatusDot(color, Modifier.graphicsLayer { alpha = pulse.value })
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun TetherSheet(title: String, dismiss: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    val palette = TetherPalette
    ModalBottomSheet(
        onDismissRequest = dismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = palette.surfaceBg,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        dragHandle = {
            Box(Modifier.padding(top = 12.dp, bottom = 8.dp).size(46.dp, 4.dp).background(palette.insetBg, CircleShape))
        }) {
        Row(Modifier.fillMaxWidth().padding(start = 20.dp, end = 14.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(title, Modifier.weight(1f), style = MaterialTheme.typography.titleLarge, color = palette.textPrimary)
            TouchIconButton(dismiss) {
                Box(Modifier.size(36.dp).background(palette.insetBg, CircleShape), contentAlignment = Alignment.Center) {
                    PluginIcon("x", palette.textPrimary, Modifier.size(17.dp), "关闭")
                }
            }
        }
        // 安全区和底部留白固定在滚动视口之外，长列表滑到底时末项仍可完整点击。
        Column(
            Modifier.fillMaxWidth().navigationBarsPadding().padding(bottom = 16.dp)
                .verticalScroll(rememberScrollState()).padding(start = 18.dp, top = 10.dp, end = 18.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
            content = content,
        )
    }
}

@Composable
internal fun SheetOption(
    label: String, icon: String?, selected: Boolean = false, detail: String? = null,
    enabled: Boolean = true, choose: () -> Unit,
) {
    val palette = TetherPalette
    val tint = when {
        selected -> palette.accentFg
        !enabled -> palette.textMuted
        else -> palette.textPrimary
    }
    Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp))
        .background(if (selected) palette.button else palette.insetBg)
        .clickable(enabled = enabled, role = Role.Button, onClick = choose)
        .heightIn(min = 52.dp).padding(horizontal = 14.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        if (icon != null) PluginIcon(icon, tint, Modifier.size(18.dp))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(label, color = tint, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)
            if (!detail.isNullOrBlank()) Text(detail, color = if (selected) palette.accentFg else palette.textSecondary,
                style = MaterialTheme.typography.bodySmall)
        }
        if (selected) PluginIcon("check", palette.accentFg, Modifier.size(18.dp), "已选中")
    }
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
