package xyz.tether.mobile

import androidx.compose.foundation.layout.size
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.addPathNodes
import androidx.compose.ui.unit.dp

// 共用 24 × 24 画布。别名共享同一份矢量，路径只在首次使用时解析。
private const val panel = "M5 3H19Q21 3 21 5V19Q21 21 19 21H5Q3 21 3 19V5Q3 3 5 3Z"
private const val circle = "M22 12A10 10 0 1 1 2 12A10 10 0 1 1 22 12Z"
private const val file = "M14 2H6Q4 2 4 4V20Q4 22 6 22H18Q20 22 20 20V8L14 2V8H20"
private const val folder = "M2 18V6Q2 4 4 4H9L12 7H20Q22 7 22 9V18Q22 20 20 20H4Q2 20 2 18Z"
private const val message = "M3 21V5Q3 3 5 3H19Q21 3 21 5V15Q21 17 19 17H8Z"

internal fun outlineVector(name: String, path: String): ImageVector =
    ImageVector.Builder(name, 24.dp, 24.dp, 24f, 24f).addPath(
        pathData = addPathNodes(path), stroke = SolidColor(Color.Black),
        strokeLineWidth = 2f, strokeLineCap = StrokeCap.Round, strokeLineJoin = StrokeJoin.Round,
    ).build()

private val pluginIcons = buildMap<String, Lazy<ImageVector>> {
    fun register(name: String, path: String, vararg aliases: String) {
        val vector = lazy { outlineVector(name, path) }
        put(name, vector)
        aliases.forEach { put(it, vector) }
    }

    register("wifi", "M2 8Q12 -1 22 8M5 12Q12 5 19 12M8.5 15.5Q12 12 15.5 15.5M12 19H12.01")
    register("network", "M9 3H15V9H9ZM3 16H9V22H3ZM15 16H21V22H15ZM12 9V13M6 16V13H18V16")
    register("file-code", file + "M10 11L7 14L10 17M14 11L17 14L14 17")
    register("file-code-corner", "M9 22H18Q20 22 20 20V8L14 2H6Q4 2 4 4V10M14 2V8H20M5 14L2 17L5 20M9 14L12 17L9 20")
    register("database", "M3 6C3 1 21 1 21 6S3 11 3 6V18C3 23 21 23 21 18V6M3 12C3 17 21 17 21 12")
    register("eye", "M2 12Q12 -3 22 12Q12 27 2 12ZM15 12A3 3 0 1 1 9 12A3 3 0 1 1 15 12Z")
    register("undo-2", "M9 4L3 10L9 16M3 10H15A6 6 0 0 1 21 16V20")
    register("triangle-alert", "M10 4Q12 1 14 4L22 18Q23 21 20 21H4Q1 21 2 18ZM12 9V13M12 17H12.01")
    register("link", "M10 13A4 4 0 0 0 16 13L21 8A4.24 4.24 0 0 0 15 2L12 5M14 11A4 4 0 0 0 8 11L3 16A4.24 4.24 0 0 0 9 22L12 19")
    register("zap", "M13 2L3 14H11L10 22L21 10H13Z")
    register("moon", "M21 13A9 9 0 0 1 11 3A9 9 0 1 0 21 13Z")
    register("sun", "M17 12A5 5 0 1 1 7 12A5 5 0 1 1 17 12ZM12 2V4M12 20V22M2 12H4M20 12H22M5 5L6.5 6.5M19 19L17.5 17.5M5 19L6.5 17.5M19 5L17.5 6.5")
    register("qr-code", "M3 3H10V10H3ZM14 3H21V10H14ZM3 14H10V21H3ZM14 14H17V17H14ZM20 14H21M21 18V21H18M14 20V21")
    register("compose", "M11 4H5Q3 4 3 6V19Q3 21 5 21H18Q20 21 20 19V13M10 11L18 3Q19 2 20 3L21 4Q22 5 21 6L13 14L9 15Z")
    register("shield", "M12 2L21 6V12Q21 18 12 22Q3 18 3 12V6Z")
    register("circle-help", circle + "M9 9A3 3 0 1 1 13 12Q12 12 12 14M12 17H12.01")
    register("inbox", "M3 13L6 4H18L21 13V20H3ZM3 13H8L10 16H14L16 13H21")
    register("server", "M4 3H20Q22 3 22 5V8Q22 10 20 10H4Q2 10 2 8V5Q2 3 4 3ZM4 14H20Q22 14 22 16V19Q22 21 20 21H4Q2 21 2 19V16Q2 14 4 14ZM6 6.5H6.1M6 17.5H6.1")
    register("monitor", "M3 4H21V16H3ZM12 16V20M8 20H16")
    register("wrap-text", "M3 6H21M3 12H17A3 3 0 0 1 17 18H13M15 16L13 18L15 20M3 18H7")
    register("file-text", file + "M8 8H10M8 13H16M8 17H14")
    register("file-diff", file + "M8 11H12M10 9V13M11 17H16", "diff")
    register("smartphone", "M7 2H17Q19 2 19 4V20Q19 22 17 22H7Q5 22 5 20V4Q5 2 7 2ZM11 18H13")
    register("square-kanban", panel + "M8 7V15M12 7V11M16 7V17")
    register("list-checks", "M3 5L5 7L8 3M11 5H21M3 12L5 14L8 10M11 12H21M3 19L5 21L8 17M11 19H21")
    register("gauge", "M4 18A10 10 0 1 1 20 18ZM11 14L16 9", "activity")
    register("messages-square", "M2 16V5Q2 3 4 3H14Q16 3 16 5V11Q16 13 14 13H6ZM8 16Q8 18 10 18H18L22 21V10Q22 8 20 8")
    register("house", "M3 10L12 3L21 10V21H15V14H9V21H3Z")
    register("paperclip", "M20 11L11 20A6 6 0 0 1 2.5 11.5L11 3A4 4 0 0 1 16.7 8.7L8.2 17.2A2 2 0 0 1 5.4 14.4L14 5.8")
    register("message-square", message)
    register("message-square-code", message + "M10 7L7 10L10 13M14 7L17 10L14 13")
    register("layers", "M12 2L22 7L12 12L2 7ZM2 12L12 17L22 12M2 17L12 22L22 17")
    register("blocks", "M3 5H10V12H3ZM3 15H10V22H3ZM13 15H20V22H13ZM17 2L22 7L17 12L12 7Z")
    register("trash-2", "M3 6H21M9 6V3H15V6M5 6L6 20Q6 21 8 21H16Q18 21 18 20L19 6M10 10V17M14 10V17", "trash", "delete")
    register("pencil", "M3 21L4 16L17 3Q18 2 19 3L21 5Q22 6 21 7L8 20ZM14 6L18 10", "edit")
    register("copy", "M15 5V4Q15 2 13 2H4Q2 2 2 4V13Q2 15 4 15H5M10 8H20Q22 8 22 10V20Q22 22 20 22H10Q8 22 8 20V10Q8 8 10 8Z")
    register("image", panel + "M10 8A2 2 0 1 1 6 8A2 2 0 1 1 10 8ZM5 21L16 10L21 15")
    register("arrow-up", "M12 20V4M5 11L12 4L19 11", "send")
    register("arrow-left", "M20 12H4M11 5L4 12L11 19")
    register("arrow-right", "M4 12H20M13 5L20 12L13 19")
    register("arrow-up-down", "M7 20V4M3 8L7 4L11 8M17 4V20M13 16L17 20L21 16")
    register("plus", "M4 12H20M12 4V20", "add")
    register("refresh-cw", "M3 10A9 9 0 0 1 18 5L21 8M21 3V8H16M21 14A9 9 0 0 1 6 19L3 16M3 21V16H8")
    register("rotate-cw", "M20 8A9 9 0 1 0 21 14M21 3V9H15")
    register("panel-left", panel + "M9 3V21")
    register("panel-left-dashed", panel + "M9 3V6M9 10V14M9 18V21")
    register("panel-left-open", panel + "M9 3V21M14 9L17 12L14 15")
    register("panel-left-close", panel + "M9 3V21M17 9L14 12L17 15")
    register("panel-right", panel + "M15 3V21")
    register("columns-2", panel + "M12 3V21")
    register("rows-2", panel + "M3 12H21")
    register("maximize-2", "M14 3H21V10M21 3L14 10M3 14V21H10M3 21L10 14")
    register("external-link", "M14 3H21V10M21 3L11 13M10 5H5Q3 5 3 7V19Q3 21 5 21H17Q19 21 19 19V14")
    register("reply", "M10 5L3 12L10 19M3 12H15Q21 12 21 19")
    register("archive", "M3 3H21V8H3ZM5 8V21H19V8M10 13H14")
    register("search", "M18 10.5A7.5 7.5 0 1 1 3 10.5A7.5 7.5 0 1 1 18 10.5ZM16 16L21 21")
    register("scan-search", "M3 7V3H7M17 3H21V7M21 17V21H17M7 21H3V17M15 11A4 4 0 1 1 7 11A4 4 0 1 1 15 11ZM14 14L17 17")
    register("folder-open", "M2 19V6Q2 4 4 4H9L12 7H19Q21 7 21 8M2 20L5 11H22L19 20Z")
    register("folder-closed", folder, "folder")
    register("folder-plus", folder + "M9 13H15M12 10V16")
    register("folders", "M6 16V3H12L15 6H22V16ZM2 9V19Q2 21 4 21H17")
    register("circle-alert", circle + "M12 7V13M12 17H12.01")
    register("circle-check", circle + "M7 12L11 16L17 9")
    register("check", "M4 12L10 18L20 6")
    register("check-square", panel + "M7 12L11 16L17 9", "square-check")
    register("x", "M6 6L18 18M6 18L18 6", "close")
    register("chevron-up", "M6 15L12 9L18 15")
    register("chevron-down", "M6 9L12 15L18 9")
    register("chevron-right", "M9 6L15 12L9 18")
    register("chevron-left", "M15 6L9 12L15 18")
    register("square", panel, "stop")
    register("play", "M6 3L21 12L6 21Z")
    register("pause", "M7 4V20M17 4V20")
    register("settings", "M10 2H14L15 5L17 6L20 5L22 9L20 11V13L22 15L20 19L17 18L15 19L14 22H10L9 19L7 18L4 19L2 15L4 13V11L2 9L4 5L7 6L9 5ZM15.5 12A3.5 3.5 0 1 1 8.5 12A3.5 3.5 0 1 1 15.5 12Z", "settings-2")
    register("ellipsis", "M5 12H5.5M12 12H12.5M19 12H19.5", "more-horizontal")
    register("ellipsis-vertical", "M12 5V5.5M12 12V12.5M12 19V19.5", "more-vertical")
    register("grip-vertical", "M9 5H9.2M15 5H15.2M9 12H9.2M15 12H15.2M9 19H9.2M15 19H15.2")
    register("wrench", "M21 8A6 6 0 0 1 13 14L6 21A2 2 0 0 1 3 18L10 11A6 6 0 0 1 16 3L13 6L14 9L17 10Z")
    register("sparkles", "M10 4Q11 12 18 13Q11 14 10 22Q9 14 2 13Q9 12 10 4ZM19 2V8M16 5H22M20 17V21M18 19H22")
    register("clock", circle + "M12 6V12L16 14")
    register("info", circle + "M12 11V17M12 7H12.01")
    register("globe", circle + "M2 12H22M12 2C6 7 6 17 12 22C18 17 18 7 12 2Z")
    register("pin", "M8 3H16L15 11L19 15H5L9 11ZM12 15V22")
    register("pin-off", "M3 3L21 21M9 9V11L5 15H15M12 15V22M10 3H16L15 10")
    register("lock-keyhole", "M7 10V7A5 5 0 0 1 17 7V10M6 10H18Q20 10 20 12V20Q20 22 18 22H6Q4 22 4 20V12Q4 10 6 10ZM12 15V17")
    register("square-terminal", panel + "M7 8L11 12L7 16M13 16H17")
    register("cable", "M5 2V5M9 2V5M3 5H11V7A4 4 0 0 1 3 7ZM7 11V18A3 3 0 0 0 10 21H11M15 22V19M19 22V19M13 19H21V17A4 4 0 0 0 13 17ZM17 13V6A3 3 0 0 0 14 3")
    register(
        "bot",
        "M12 6.5V2.5H8" +
            "M6 6.5H18A2.5 2.5 0 0 1 20.5 9V18.5A2.5 2.5 0 0 1 18 21H6" +
            "A2.5 2.5 0 0 1 3.5 18.5V9A2.5 2.5 0 0 1 6 6.5Z" +
            "M2 13.75H3.5M20.5 13.75H22M9 12.25V15.25M15 12.25V15.25",
        "brain",
    )
    register("locate-fixed", "M20 12A8 8 0 1 1 4 12A8 8 0 1 1 20 12ZM12 2V5M12 19V22M2 12H5M19 12H22M14 12A2 2 0 1 1 10 12A2 2 0 1 1 14 12Z")
    register("dot", "M13 12A1 1 0 1 1 11 12A1 1 0 1 1 13 12Z")
}

internal fun hasPluginIcon(name: String?) = name in pluginIcons

internal fun pluginVector(name: String?): ImageVector =
    (pluginIcons[name] ?: pluginIcons.getValue("blocks")).value

@Composable
internal fun PluginIcon(
    name: String?,
    tint: Color,
    modifier: Modifier = Modifier.size(18.dp),
    contentDescription: String? = null,
) {
    Icon(pluginVector(name), contentDescription, modifier, tint)
}
