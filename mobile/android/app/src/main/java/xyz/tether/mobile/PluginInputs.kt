package xyz.tether.mobile

import androidx.collection.LruCache
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.*
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flow
import kotlinx.serialization.json.*

import android.graphics.BitmapFactory
import android.util.Base64
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.key.*
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue

internal class PluginDraft(val inputAction: String? = null) {
    fun change(next: TextFieldValue, node: JsonObject): JsonObject? =
        if (edit(next,inputAction == null && node.flag("emit_on_change",true)))
            buildJsonObject { put("value",next.text) } else null

    fun submit(node: JsonObject) = buildJsonObject {
        put("value",field.text)
        if (inputAction == null && node.flag("submit_on_enter")) {
            put("trigger","submit")
            if (images.isNotEmpty()) put("images",JsonArray(images.toList()))
        }
    }

    var field by mutableStateOf(TextFieldValue())
    val images = mutableStateListOf<JsonObject>()
    private var revision: JsonElement? = null
    private var declared: String? = null
    private val pending = mutableListOf<String>()

    fun sync(value: String, version: JsonElement?) {
        if (version == revision && declared == value) return
        declared = value
        if (version != revision) {
            images.clear()
            revision = version
        } else {
            val ack = pending.indexOf(value)
            if (ack >= 0) {
                pending.subList(0,ack+1).clear()
                return
            }
        }
        pending.clear()
        field = TextFieldValue(value,TextRange(value.length))
    }

    fun edit(next: TextFieldValue, emit: Boolean): Boolean {
        val changed = next.composition == null && (field.composition != null || next.text != field.text)
        field = next
        if (changed && emit) pending.add(next.text)
        return changed && emit
    }
}

internal data class PluginImageKey(val plugin: String, val workspace: String?, val path: String)

private fun decodeImage(data: String): android.graphics.Bitmap? {
    val bytes = Base64.decode(data,Base64.DEFAULT)
    val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes,0,bytes.size,options)
    options.inJustDecodeBounds = false
    options.inSampleSize = 1
    while (maxOf(options.outWidth,options.outHeight) / options.inSampleSize > 1280)
        options.inSampleSize *= 2
    return BitmapFactory.decodeByteArray(bytes,0,bytes.size,options)
}

// 同一路径允许原地换图。到期时间从解码结束开始计算，所有同键订阅者共享一次刷新。
internal const val PLUGIN_IMAGE_TTL_MS = 30_000L

internal class PluginImageCache<T : Any>(
    private val scope: CoroutineScope,
    private val now: () -> Long = { System.nanoTime() / 1_000_000L },
    byteCount: (T) -> Int,
) {
    private data class Entry<T>(val image: T, val expiresAt: Long)
    private val cache = object : LruCache<PluginImageKey, Entry<T>>(24 * 1024 * 1024) {
        override fun sizeOf(key: PluginImageKey, value: Entry<T>) = byteCount(value.image)
    }
    private val requests = mutableMapOf<PluginImageKey, Deferred<Entry<T>?>>()

    private fun fresh(key: PluginImageKey) = cache.get(key)?.takeIf { now() < it.expiresAt }

    fun current(key: PluginImageKey) = fresh(key)?.image

    fun watch(key: PluginImageKey, load: suspend () -> T?) = flow {
        while (true) {
            // 请求表由 Compose 主线程持有。共享任务属于宿主，不随单个头像离开而取消。
            val entry = fresh(key) ?: requests.getOrPut(key) {
                scope.async(start = CoroutineStart.LAZY) {
                    val result = load()?.let { Entry(it, now() + PLUGIN_IMAGE_TTL_MS) }
                    if (result != null) cache.put(key, result)
                    requests.remove(key)
                    result
                }
            }.await()
            emit(entry?.image)
            delay(if (entry == null) PLUGIN_IMAGE_TTL_MS else (entry.expiresAt - now()).coerceAtLeast(1))
        }
    }
}

internal fun MobilePlugins.localImage(key: PluginImageKey) = images.watch(key) {
    runCatching {
        val data = call("read_local_image", key.plugin) { put("path", key.path) }.jsonObject
        withContext(Dispatchers.IO) { decodeImage(data.str("data_base64")) }
    }.getOrNull()
}

@Composable
internal fun PluginUi.PluginImage(n: JsonObject) {
    val cacheKey = PluginImageKey(slot.id,host.workspaceId,n.str("path"))
    val encoded = n.str("data_base64",n.str("data_url").substringAfter(','))
    val bitmap by produceState<android.graphics.Bitmap?>(null,cacheKey,encoded) {
        value = null
        value = if (encoded.isEmpty()) host.localImage(cacheKey).first()
            else withContext(Dispatchers.IO) { runCatching { decodeImage(encoded) }.getOrNull() }
    }
    bitmap?.let { Image(it.asImageBitmap(),n.str("alt"),Modifier.sizeIn(maxWidth = 280.dp,maxHeight = 200.dp)) }
        ?: Text(n.str("alt","图片"))
}

@Composable
private fun PluginUi.imagePicker(key: String): () -> Unit {
    val resolver = LocalContext.current.contentResolver
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.GetMultipleContents()) { uris ->
        val draft = drafts[key]?.takeIf { key in mountedInputs } ?: return@rememberLauncherForActivityResult
        host.runRpc {
            uris.take(6 - draft.images.size).forEach { uri ->
                val image = withContext(Dispatchers.IO) {
                    val data = encodeUploadImage(resolver,uri)
                    val bytes = Base64.decode(data,Base64.DEFAULT)
                    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
                    BitmapFactory.decodeByteArray(bytes,0,bytes.size,bounds)
                    buildJsonObject {
                        put("media_type","image/jpeg"); put("data_base64",data)
                        put("filename","image-${System.currentTimeMillis()}.jpg")
                        put("width",bounds.outWidth); put("height",bounds.outHeight)
                    }
                }
                draft.images.add(image)
            }
        }
    }
    return { picker.launch("image/*") }
}

// 按钮底色只绘制在内层，外层保留点击范围。嵌套的操作组继承消息或输入卡的规格。
internal enum class PluginButtonSize(val height: Dp, val icon: Dp, val radius: Dp) {
    Message(27.dp, 13.dp, 7.dp),
    Composer(35.dp, 17.dp, 10.dp),
    ExtraSmall(28.dp, 14.dp, 7.dp),
    Small(32.dp, 16.dp, 8.dp),
    Regular(34.dp, 18.dp, 9.dp),
    FullWidth(44.dp, 18.dp, 10.dp),
}

internal val LocalPluginButtonSize = staticCompositionLocalOf<PluginButtonSize?> { null }

@Composable
internal fun PluginUi.PluginButton(n: JsonObject) {
    val menuItems = n.nodes("menu_items")
    var menuOpen by remember(slot, n) { mutableStateOf(false) }
    val pick = n.str("pick_images_for_key")
    val picker = if (pick.isNotBlank()) imagePicker(pick) else null
    val label = n.str("label",n.str("tooltip"))
    val action: () -> Unit = {
        val keys = n.arr("include_input_keys").map { it.jsonPrimitive.content }
        when {
            menuItems.isNotEmpty() -> menuOpen = true
            n.str("diff_action").isNotBlank() && n.str("diff_key").isNotBlank() -> {
                host.editors.findDocument(slot.id, n.str("diff_key"))?.command(n.str("diff_action"), ::send)
            }
            picker != null -> picker()
            keys.isEmpty() -> fire(n)
            else -> {
                val fields = drafts.filterKeys { it in keys && it in mountedInputs }
                val pictures = fields.filterValues { it.images.isNotEmpty() }
                send(n.str("action_id"),buildJsonObject {
                    when(val original = n["payload"]) {
                        null,JsonNull -> Unit
                        is JsonObject -> original.forEach { (k,v) -> if (k != "input_images") put(k,v) }
                        else -> put("value",original)
                    }
                    put("inputs", host.editors.collectInputs(slot.id,keys,fields,mountedEditors))
                    if (pictures.isNotEmpty()) putJsonObject("input_images") {
                        pictures.forEach { (k,v) -> put(k,JsonArray(v.images.toList())) }
                    }
                })
            }
        }
    }
    val palette = TetherPalette
    val enabled = !n.flag("disabled")
    val style = n.str("tone")
    val primary = style == "primary"
    val fullWidth = n.flag("full_width")
    val size = LocalPluginButtonSize.current ?: when {
        fullWidth && primary -> PluginButtonSize.FullWidth
        n.str("size") == "xs" -> PluginButtonSize.ExtraSmall
        n.str("size") == "sm" || slot.slot == "main_header" -> PluginButtonSize.Small
        else -> PluginButtonSize.Regular
    }
    val icon = n.str("icon").ifBlank {
        when (label) {
            "‹" -> "chevron-left"
            "›" -> "chevron-right"
            else -> ""
        }
    }.takeIf { !n.flag("icon_only") || hasPluginIcon(it) }.orEmpty()
    val iconOnly = icon.isNotBlank() && (n.flag("icon_only") || n.str("icon").isBlank() || label.isBlank())
    val background = when {
        !enabled -> palette.insetBg
        primary -> palette.button
        style == "secondary" -> palette.insetBg
        else -> Color.Transparent
    }
    val foreground = when {
        !enabled -> palette.textMuted
        primary -> palette.accentFg
        style == "ghost" || style == "secondary" || iconOnly && style.isEmpty() -> palette.textSecondary
        else -> tone(style.ifBlank { "primary" })
    }
    val shape = RoundedCornerShape(size.radius)
    val hitWidth = when {
        fullWidth -> Modifier.fillMaxWidth()
        iconOnly && slot.slot == "main_header" -> Modifier.widthIn(min = 32.dp)
        iconOnly && size != PluginButtonSize.Message -> Modifier.widthIn(min = 48.dp)
        else -> Modifier.widthIn(min = 36.dp)
    }
    // 点击热区比按钮本体大，按压反馈只画在本体的圆角内。
    val interaction = remember { MutableInteractionSource() }
    Box {
        Box(
            hitWidth.clip(shape).clickable(interactionSource = interaction, indication = null,
                enabled = enabled, role = Role.Button, onClick = action)
                .heightIn(min = size.height + 6.dp),
            contentAlignment = Alignment.Center,
        ) {
            val face = when {
                iconOnly -> Modifier.size(size.height)
                fullWidth -> Modifier.fillMaxWidth()
                else -> Modifier
            }
            Row(
                face.clip(shape).background(background).indication(interaction, LocalIndication.current)
                    .heightIn(min = size.height)
                    .padding(horizontal = if (iconOnly) 0.dp else 8.dp),
                horizontalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterHorizontally),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (icon.isNotBlank()) PluginIcon(icon, foreground, Modifier.size(size.icon),
                    if (iconOnly) label.ifBlank { n.str("tooltip") } else null)
                if (!iconOnly) Text(label, color = foreground, maxLines = 1, overflow = TextOverflow.Ellipsis,
                    style = if (size == PluginButtonSize.Message || size == PluginButtonSize.ExtraSmall ||
                        size == PluginButtonSize.Small) MaterialTheme.typography.labelMedium
                    else MaterialTheme.typography.labelLarge)
            }
        }
        if (menuItems.isNotEmpty()) {
            DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                menuItems.forEach { item ->
                    val itemIcon = item.str("icon")
                    val tint = if (item.str("tone") == "danger") palette.errorText else palette.textPrimary
                    DropdownMenuItem(
                        text = { Text(item.str("label"), maxLines = 2, overflow = TextOverflow.Ellipsis) },
                        leadingIcon = if (hasPluginIcon(itemIcon)) {
                            { PluginIcon(itemIcon, LocalContentColor.current, Modifier.size(18.dp)) }
                        } else null,
                        colors = MenuDefaults.itemColors(textColor = tint, leadingIconColor = tint),
                        enabled = !item.flag("disabled") && item.str("action_id").isNotBlank(),
                        onClick = {
                            menuOpen = false
                            fire(item)
                        },
                    )
                }
            }
        }
    }
}

internal fun completionText(field: TextFieldValue, replacement: String): TextFieldValue {
    val end = field.selection.end
    val start = field.text.take(end).indexOfLast { it.isWhitespace() } + 1
    var stop = end
    while (stop < field.text.length && !field.text[stop].isWhitespace()) stop++
    val insert = if (stop == field.text.length) "$replacement " else replacement
    return TextFieldValue(field.text.replaceRange(start,stop,insert),TextRange(start + replacement.length + 1))
}

internal fun MutableMap<String,PluginDraft>.activeDraft(key: String, node: JsonObject): PluginDraft {
    val action = node.str("action_id").takeIf { node.str("kind") == "input" }
    return get(key)?.takeIf { it.inputAction == action } ?: PluginDraft(action).also { put(key,it) }
}

@Composable
internal fun PluginUi.Editor(n: JsonObject) {
    val single = n.str("kind") == "input"
    val composer = n.str("kind") == "chat_composer"
    val palette = TetherPalette
    val action = n.str("action_id")
    val key = n.str("input_key",n.str("key",action))
    val draft = drafts.activeDraft(key,n)
    DisposableEffect(this,key,draft,n.flag("allow_images")) {
        mountedInputs.add(key)
        if (!n.flag("allow_images")) draft.images.clear()
        onDispose { mountedInputs.remove(key) }
    }
    draft.sync(n.str("value"),n["revision"])
    val field = draft.field
    var focused by remember { mutableStateOf(false) }
    val submit = n.flag("submit_on_enter")
    val rows = if (single || composer) 1 else n.num("rows", 3).coerceAtLeast(1)
    fun change(next: TextFieldValue) {
        draft.change(next,n)?.let { send(action,it) }
    }
    val end = field.selection.end
    val word = field.text.take(end).takeLastWhile { !it.isWhitespace() }
    var dismissed by remember(field,draft) { mutableStateOf(false) }
    var highlight by remember(word) { mutableIntStateOf(0) }
    val group = if (!single && focused && field.selection.collapsed && field.composition == null && !dismissed)
        n.nodes("completions").firstOrNull { word.startsWith(it.str("trigger")) } else null
    val trigger = group?.str("trigger").orEmpty()
    val query = word.removePrefix(trigger)
    val items = group?.nodes("items").orEmpty().filter { o ->
        listOf("value","label","detail").any { o.str(it).contains(query,true) }
    }.sortedByDescending { it.str("value").startsWith(query,true) }
    val selected = highlight.coerceAtMost(items.lastIndex)
    fun accept(item: JsonObject) {
        change(completionText(field,trigger + item.str("value")))
    }
    fun confirm() {
        if (selected >= 0) accept(items[selected]) else send(action,draft.submit(n))
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (n.flag("allow_images")) {
            val showPicker = !composer || n.nodes("leading_actions").none { it.str("pick_images_for_key") == key }
            if (draft.images.isNotEmpty() || showPicker) Row(
                Modifier.fillMaxWidth().pluginHorizontalScroll().padding(bottom = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically,
            ) {
                draft.images.forEach { image ->
                    Box(Modifier.size(66.dp).clip(RoundedCornerShape(8.dp)).clickable { draft.images.remove(image) }) {
                        PluginImage(image)
                        PluginIcon("x", palette.textPrimary, Modifier.align(Alignment.TopEnd).size(20.dp)
                            .background(palette.surfaceBg, RoundedCornerShape(50)).padding(2.dp), "移除图片")
                    }
                }
                if (showPicker) TouchIconButton(imagePicker(key)) {
                    PluginIcon("image", palette.textSecondary, contentDescription = "添加图片")
                }
            }
        }
        if (items.isNotEmpty()) androidx.compose.ui.window.Popup(
            alignment = Alignment.BottomStart,offset = androidx.compose.ui.unit.IntOffset(0,-140),
            onDismissRequest = { dismissed = true }
        ) {
            Surface(shadowElevation = 6.dp) {
                val list = androidx.compose.foundation.lazy.rememberLazyListState()
                LaunchedEffect(selected) { list.scrollToItem(selected) }
                androidx.compose.foundation.lazy.LazyColumn(Modifier.heightIn(max = 192.dp),state = list) {
                    items(items.size) { i ->
                        val item = items[i]
                        Row(
                            Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp))
                                .background(if (i == selected) palette.button else palette.insetBg)
                                .clickable(role = Role.Button) { accept(item) }.padding(14.dp, 12.dp),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            if (item.any { (field, value) -> field.startsWith("avatar_") && value != JsonNull }) {
                                PluginAvatar(item, item.str("label"), 22, tone(item.str("tone", "accent")), "avatar_")
                            }
                            Text(item.str("label")+" "+item.str("badge")+" "+item.str("detail"),
                                color = if (i == selected) palette.accentFg else palette.textPrimary,
                                style = MaterialTheme.typography.labelLarge)
                        }
                    }
                }
            }
        }
        val input = Modifier.fillMaxWidth().onFocusChanged { focused = it.isFocused }.onPreviewKeyEvent {
            if (it.type != KeyEventType.KeyDown || field.composition != null) return@onPreviewKeyEvent false
            when {
                selected >= 0 && it.key == Key.DirectionDown -> highlight = (selected + 1) % items.size
                selected >= 0 && it.key == Key.DirectionUp -> highlight = (selected + items.size - 1) % items.size
                selected >= 0 && it.key == Key.Escape -> dismissed = true
                selected >= 0 && (it.key == Key.Tab || it.key == Key.Enter) -> confirm()
                single && it.key == Key.Enter && (it.isShiftPressed || it.isMetaPressed || it.isCtrlPressed) -> Unit
                it.key == Key.Enter && !it.isShiftPressed && (single || submit || it.isMetaPressed) -> confirm()
                else -> return@onPreviewKeyEvent false
            }
            true
        }
        val options = KeyboardOptions(imeAction = when {
            single -> ImeAction.Done
            submit -> ImeAction.Send
            else -> ImeAction.Default
        })
        val actions = KeyboardActions(onSend = { confirm() }, onDone = { confirm() })
        val maxRows = if (single) 1 else n.num("max_rows", if (composer) 5 else rows).coerceAtLeast(rows)
        val placeholder = n.str("placeholder").ifBlank { n.str("label") }
        if (single || composer || maxRows == 1) {
            val shape = RoundedCornerShape(10.dp)
            BasicTextField(
                value = field, onValueChange = ::change, modifier = input.semantics {
                    if (n.str("label").isNotBlank()) contentDescription = n.str("label")
                },
                textStyle = MaterialTheme.typography.bodyMedium.copy(color = palette.textPrimary),
                singleLine = single, minLines = rows, maxLines = maxRows,
                cursorBrush = SolidColor(palette.button), keyboardOptions = options, keyboardActions = actions,
                decorationBox = { inner ->
                    val frame = if (composer) Modifier.heightIn(min = 34.dp).padding(horizontal = 6.dp, vertical = 5.dp)
                        else Modifier.heightIn(min = 38.dp).clip(shape)
                            .background(if (focused) palette.surfaceBg else palette.insetBg)
                            .padding(horizontal = 10.dp)
                    Box(frame.fillMaxWidth(), contentAlignment = Alignment.CenterStart) {
                        if (field.text.isEmpty()) Text(placeholder, style = MaterialTheme.typography.bodyMedium,
                            color = palette.textSecondary, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        inner()
                    }
                },
            )
        } else {
            OutlinedTextField(field, ::change, input, colors = pluginFieldColors(), placeholder = { Text(placeholder, maxLines = 1) },
                label = n["label"]?.let { { Text(n.str("label")) } }, minLines = rows, maxLines = maxRows,
                keyboardOptions = options, keyboardActions = actions)
        }
    }
}
