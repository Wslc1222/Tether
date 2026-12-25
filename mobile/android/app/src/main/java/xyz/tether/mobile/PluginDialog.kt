package xyz.tether.mobile

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.ui.Alignment
import androidx.compose.ui.semantics.Role
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import kotlinx.serialization.json.*
import kotlin.math.abs
import kotlin.math.round

// 同一 Feed 的恢复认证也会分配新的远程视口，旧 request_id 不能复用。
internal class PluginDialogs {
    private data class Owner(val host: String?, val auth: Long, val snapshot: Long, val stream: String?)
    private var owner: Owner? = null
    private var forms = mutableStateListOf<PluginForm>()

    fun bind(connection: EndpointState): MutableList<PluginForm> {
        val state = connection.sessionState
        val next = if (connection.phase == ConnectionPhase.CONNECTED)
            Owner(connection.hostKey,connection.authentication,state.snapshotGeneration,state.streamId) else null
        if (owner != next) {
            forms = mutableStateListOf()
            owner = next
        }
        return forms
    }
}

internal class PluginForm(val request: JsonObject) {
    val spec = request.getValue("dialog").jsonObject
    val fields = spec.nodes("fields")
    val values = mutableStateMapOf<String,JsonPrimitive>()

    init {
        fields.forEach { field ->
            val default = (field["default"] as? JsonPrimitive)?.takeUnless { it == JsonNull }
            val text = default?.takeIf { it.isString }?.content
            values[field.str("key")] = when (field.str("kind")) {
                "boolean" -> JsonPrimitive(default?.takeUnless { it.isString }?.booleanOrNull ?: false)
                "number" -> JsonPrimitive(default?.takeIf {
                    !it.isString && it.doubleOrNull?.isFinite() == true
                }?.content.orEmpty())
                "text","textarea","multiline" -> JsonPrimitive(text.orEmpty())
                else -> JsonPrimitive(text)
            }
        }
    }

    var error by mutableStateOf<String?>(null)
        private set

    var submitting by mutableStateOf(false)
        private set

    fun begin(submit: Boolean): JsonObject? {
        if (submitting) return null
        val params = response(submit) ?: return null
        error = null
        submitting = true
        return params
    }

    fun finish(failure: Throwable?): Boolean {
        if (failure == null || (failure as? RemoteCallException)?.code == "not_found") return true
        submitting = false
        error = failure.message ?: "表单发送失败，请重试"
        return false
    }

    fun response(submitted: Boolean): JsonObject? {
        val result = mutableMapOf<String,JsonElement>()
        if (submitted) for (field in fields) {
            val key = field.str("key")
            val label = field.str("label")
            val value = values.getValue(key)
            val text = value.contentOrNull.orEmpty()
            if (field.flag("required") && text.isBlank()) {
                error = "请填写$label"
                return null
            }
            result[key] = if (field.str("kind") == "number" && text.isNotEmpty()) {
                val number = text.toDoubleOrNull()
                if (number == null || !number.isFinite()) {
                    error = "请填写有效的$label"
                    return null
                }
                val min = field.str("min").toDoubleOrNull()
                val max = field.str("max").toDoubleOrNull()
                val step = field.str("step").toDoubleOrNull()
                val steps = step?.let { (number - (min ?: 0.0)) / it }
                error = when {
                    min != null && number < min -> "${label}不能小于$min"
                    max != null && number > max -> "${label}不能大于$max"
                    steps != null && (!steps.isFinite() || abs(steps - round(steps)) > 1e-8) ->
                        "${label}请从 ${min ?: 0.0} 起按 $step 递增"
                    else -> null
                }
                if (error != null) return null
                JsonPrimitive(number)
            } else value
        }
        return buildJsonObject {
            put("request_id",request.str("request_id"))
            put("submitted",submitted)
            put("values",JsonObject(result))
        }
    }
}

@Composable
internal fun pluginFieldColors() = OutlinedTextFieldDefaults.colors(
    focusedContainerColor = TetherPalette.surfaceBg,
    unfocusedContainerColor = TetherPalette.insetBg,
    focusedBorderColor = TetherPalette.button,
    unfocusedBorderColor = TetherPalette.controlBorder,
    focusedTextColor = TetherPalette.textPrimary,
    unfocusedTextColor = TetherPalette.textPrimary,
    cursorColor = TetherPalette.button,
)

@Composable
internal fun MobilePlugins.PluginDialog(form: PluginForm, state: SessionState, close: () -> Unit) {
    val spec = form.spec
    fun respond(submit: Boolean) {
        val params = form.begin(submit) ?: return
        scope.launch {
            val failure = runCatching { endpoint.rpc("plugins.respond_dialog",host,params) }.exceptionOrNull()
            if (form.finish(failure)) close()
        }
    }
    AlertDialog(
        onDismissRequest = { respond(false) },
        containerColor = TetherPalette.surfaceBg,
        title = { Text(spec.str("title")) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()),verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (spec.str("description").isNotBlank()) Text(spec.str("description"))
                for (field in form.fields) {
                    val key = field.str("key")
                    val value = form.values.getValue(key)
                    val label = field.str("label") + if (field.flag("required")) " *" else ""
                    val kind = field.str("kind")
                    when (kind) {
                        "boolean" -> Row(
                            Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(MaterialTheme.shapes.medium).toggleable(
                                value.booleanOrNull == true, enabled = !form.submitting, role = Role.Switch,
                            ) { form.values[key] = JsonPrimitive(it) },
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Text(label,Modifier.weight(1f))
                            Switch(value.booleanOrNull == true, null, enabled = !form.submitting)
                        }
                        "select","runner","workspace","bot","brain" -> {
                            val options = when (kind) {
                                "runner" -> state.runners.associate { it.id to it.displayName }
                                "workspace" -> state.workspaces.associate { it.id to it.name }
                                "bot","brain" -> state.bots.associate { it.id to it.displayName }
                                else -> field.nodes("options").associate { it.str("value") to it.str("label") }
                            }
                            Text(label)
                            Choice(value.contentOrNull.orEmpty(),options,field.str("placeholder","请选择"),enabled = !form.submitting) {
                                form.values[key] = JsonPrimitive(it)
                            }
                        }
                        else -> {
                            val multiline = kind == "textarea" || kind == "multiline"
                            OutlinedTextField(value.contentOrNull.orEmpty(),{ form.values[key] = JsonPrimitive(it) },
                                Modifier.fillMaxWidth().heightIn(min = 48.dp), colors = pluginFieldColors(), enabled = !form.submitting,label = { Text(label) },
                                placeholder = { Text(field.str("placeholder")) },
                                singleLine = !multiline,minLines = if (multiline) 3 else 1,
                                visualTransformation = if (field.flag("secret")) PasswordVisualTransformation() else VisualTransformation.None)
                        }
                    }
                    if (field.str("description").isNotBlank()) Text(field.str("description"),style = MaterialTheme.typography.bodySmall)
                }
                form.error?.let { Text(it,color = TetherPalette.errorText) }
            }
        },
        confirmButton = { Button({ respond(true) }, Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp), enabled = !form.submitting) { Text(if (form.submitting) "发送中…" else spec.str("submit_label","确认")) } },
        dismissButton = { TextButton({ respond(false) }, Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp), enabled = !form.submitting) { Text(spec.str("cancel_label","取消")) } },
    )
}
