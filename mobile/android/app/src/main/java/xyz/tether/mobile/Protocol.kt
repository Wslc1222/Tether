package xyz.tether.mobile

import java.net.URI
import java.net.URLDecoder
import kotlinx.serialization.EncodeDefault
import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.JsonTransformingSerializer
import kotlinx.serialization.json.jsonObject

val WireJson = Json {
    ignoreUnknownKeys = true
    coerceInputValues = true
}

internal fun relayRoot(relay: String): String {
    val root = relay.trim().removeSuffix("/")
    val uri = runCatching { URI(root) }.getOrNull()
    val scheme = uri?.scheme?.lowercase()
    require(
        uri != null && (scheme == "wss" || scheme == "ws") &&
            uri.host != null && uri.rawUserInfo == null && uri.rawQuery == null &&
            uri.rawFragment == null && uri.rawPath.isNullOrEmpty() &&
            (uri.port == -1 || uri.port in 1..65535),
    ) { "请输入 wss:// 或 ws:// 开头的中继根地址" }
    return scheme + root.substring(uri.scheme.length)
}

class PairingRequest private constructor(
    val relay: String,
    val hostId: String,
    val code: String,
    val name: String?,
    val access: String?,
) {
    companion object {
        private val hostPattern = Regex("[A-Za-z0-9_-]{6,64}")
        private val codePattern = Regex("[A-Za-z0-9]{6,8}")

        fun parse(value: String): PairingRequest {
            val uri = runCatching { URI(value.trim()) }.getOrNull()
            require(
                uri != null && uri.scheme.equals("tether", ignoreCase = true) &&
                    uri.rawAuthority.equals("pair", ignoreCase = true) &&
                    uri.rawPath.isNullOrEmpty() && uri.rawFragment == null,
            ) { "配对链接应以 tether://pair? 开头" }
            val params = mutableMapOf<String, String>()
            for (param in uri.rawQuery.orEmpty().split('&').filter(String::isNotEmpty)) {
                val parts = param.split('=', limit = 2)
                require(parts.size == 2) { "配对链接参数格式无效" }
                val key = URLDecoder.decode(parts[0], "UTF-8")
                require(key.isNotEmpty() && key !in params) { "配对链接包含无效或重复的参数" }
                params[key] = URLDecoder.decode(parts[1], "UTF-8")
            }
            return manual(
                params["relay"].orEmpty(),
                params["host_id"].orEmpty(),
                params["code"].orEmpty(),
                params["name"],
                params["access"],
            )
        }

        fun manual(
            relay: String,
            hostId: String,
            code: String,
            name: String? = null,
            access: String? = null,
        ): PairingRequest {
            val root = relayRoot(relay)
            val id = hostId.trim()
            val validatedCode = code.trim()
            require(hostPattern.matches(id)) { "主机 ID 需要 6–64 位字母、数字、下划线或连字符" }
            require(codePattern.matches(validatedCode)) { "配对码需要 6–8 位字母或数字" }
            return PairingRequest(
                root,
                id,
                validatedCode,
                name?.trim()?.takeIf(String::isNotEmpty),
                access?.takeIf(String::isNotEmpty),
            )
        }
    }
}

@Serializable
sealed interface RelayFrame {
    @Serializable
    @SerialName("relay.ping")
    data class Ping(val ts: Long) : RelayFrame

    @Serializable
    @SerialName("relay.pong")
    data class Pong(val ts: Long, @SerialName("relay_ts") val relayTs: Long) : RelayFrame

    @Serializable
    @SerialName("relay.host_status")
    data class HostStatus(@SerialName("host_id") val hostId: String, val online: Boolean) : RelayFrame

    @Serializable
    @SerialName("relay.host_ready")
    data class HostReady(@SerialName("host_id") val hostId: String) : RelayFrame

    @Serializable
    @SerialName("relay.client_connected")
    data class ClientConnected(@SerialName("conn_id") val connId: String) : RelayFrame

    @Serializable
    @SerialName("relay.client_disconnected")
    data class ClientDisconnected(@SerialName("conn_id") val connId: String) : RelayFrame

    @Serializable
    @SerialName("relay.forward")
    data class Forward(val payload: AppFrame, @SerialName("conn_id") val connId: String? = null) : RelayFrame

    @Serializable
    @SerialName("relay.broadcast")
    data class Broadcast(val payload: AppFrame, @SerialName("conn_ids") val connIds: List<String>? = null) : RelayFrame
}

@Serializable
sealed interface AppFrame {
    @Serializable
    @SerialName("auth.pair")
    data class Pair(
        @SerialName("pair_code") val pairCode: String,
        @SerialName("device_id") val deviceId: String,
        @SerialName("device_name") val deviceName: String,
    ) : AppFrame

    @Serializable
    @SerialName("auth.lan_request")
    data class LanRequest(
        @SerialName("device_id") val deviceId: String,
        @SerialName("device_name") val deviceName: String,
        val nonce: String,
        @SerialName("initiated_by") val initiatedBy: String,
    ) : AppFrame

    @Serializable
    @SerialName("auth.lan_pending")
    data class LanPending(
        @SerialName("request_id") val requestId: String,
        @SerialName("expires_in_sec") val expiresInSec: Int,
    ) : AppFrame

    @Serializable
    @SerialName("auth.paired")
    data class Paired(
        @SerialName("device_id") val deviceId: String,
        @SerialName("device_token") val deviceToken: String,
        @SerialName("host_info") val hostInfo: HostInfo,
        @SerialName("cert_fingerprint") val certFingerprint: String? = null,
        @SerialName("relay_config") val relayConfig: JsonElement? = null,
    ) : AppFrame

    @Serializable
    @SerialName("auth.hello")
    @OptIn(ExperimentalSerializationApi::class)
    data class Hello(
        @SerialName("device_id") val deviceId: String,
        @SerialName("device_token") val deviceToken: String,
        @SerialName("since_seq") val sinceSeq: Long,
        @EncodeDefault @SerialName("snapshot_mode") val snapshotMode: String = "compact",
        @SerialName("stream_id") val streamId: String? = null,
        @EncodeDefault val capabilities: List<String> = listOf("bots", "snapshot_sync"),
    ) : AppFrame

    @Serializable
    @SerialName("auth.probe")
    data class Probe(
        @SerialName("device_id") val deviceId: String,
        @SerialName("device_token") val deviceToken: String,
    ) : AppFrame

    @Serializable
    @SerialName("auth.probe_ok")
    data class ProbeOk(
        @SerialName("host_info") val hostInfo: HostInfo,
        @SerialName("runner_ids") val runnerIds: List<String>,
        @SerialName("pending_count") val pendingCount: Int,
        @SerialName("running_count") val runningCount: Int,
        @SerialName("session_total") val sessionTotal: Int,
    ) : AppFrame

    @Serializable
    @SerialName("auth.ok")
    data class Ok(
        @SerialName("host_info") val hostInfo: HostInfo,
        @SerialName("latest_seq") val latestSeq: Long,
        val snapshot: Snapshot,
        @SerialName("missed_events")
        @Serializable(with = MissedEventsSerializer::class)
        val missedEvents: List<Event> = emptyList(),
        @SerialName("stream_id") val streamId: String? = null,
        @SerialName("relay_config") val relayConfig: JsonElement? = null,
    ) : AppFrame

    @Serializable
    @SerialName("auth.error")
    data class AuthError(val code: String, val message: String) : AppFrame

    @Serializable
    @SerialName("rpc.req")
    data class RpcRequest(val id: String, val method: String, val params: JsonObject) : AppFrame

    @Serializable
    @SerialName("rpc.res")
    data class RpcResponse(
        val id: String,
        val ok: Boolean,
        val result: JsonElement? = null,
        val error: RpcError? = null,
    ) : AppFrame

    @Serializable
    @SerialName("event")
    data class Event(val seq: Long, val event: String, val data: JsonObject) : AppFrame {
        // 视口事件（含 navigate 和 dialog）仅在当前连接有效，不参与 Feed 重放。
        val isLivePluginEvent: Boolean get() = seq == 0L && when (event) {
            "plugins.view_updated", "plugins.view_patched",
            "plugins.surface_event", "plugins.webview_event" -> true
            else -> false
        }

        val isSnapshotInvalidated get() = seq == 0L && event == "mobile.snapshot_invalidated"
        fun hasGapAfter(cursor: Long) = seq > cursor && seq - cursor > 1L
        fun acceptsAfter(cursor: Long) = isLivePluginEvent || (seq > 0 && seq == cursor + 1)

        val payload: EventPayload by lazy(LazyThreadSafetyMode.NONE) {
            when (event) {
                "mobile.summary_updated" -> deserializeData<MobileSummaryUpdated>()
                "core.session_updated" -> deserializeData<SessionUpdated>()
                "core.session_deleted" -> deserializeData<SessionDeleted>()
                "core.session_event" -> deserializeData<SessionEventAppended>()
                "core.usage_updated" -> deserializeData<UsageUpdated>()
                "core.account_updated" -> deserializeData<AccountUpdated>()
                "core.runners_updated" -> deserializeData<RunnersUpdated>()
                "core.workspace_changed" -> deserializeData<WorkspaceChanged>()
                "core.permission_mode_updated" -> deserializeData<PermissionModeUpdated>()
                "core.approval_updated" -> deserializeData<ApprovalUpdated>()
                "core.question_updated" -> deserializeData<QuestionUpdated>()
                "bots.status_changed", "brains.status_changed" -> deserializeData<BotStatusChanged>()
                // Queue updates have no Android surface. Their sequences still advance the cursor.
                "plugins.changed", "plugins.view_updated", "plugins.view_patched",
                "plugins.surface_event", "plugins.webview_event" -> deserializeData<PluginEvent>()
                else -> EventPayload.Ignored
            }
        }

        private inline fun <reified T : EventPayload> deserializeData(): T =
            WireJson.decodeFromJsonElement(kotlinx.serialization.serializer(), data)

        inline fun <reified T : EventPayload> decodeData(): T = payload as T
    }
}

object MissedEventsSerializer : JsonTransformingSerializer<List<AppFrame.Event>>(
    ListSerializer(AppFrame.Event.serializer()),
) {
    override fun transformSerialize(element: JsonElement): JsonElement = JsonArray(
        (element as JsonArray).map { JsonObject(mapOf("type" to JsonPrimitive("event")) + it.jsonObject) },
    )
}

@Serializable
data class RpcError(val code: String, val message: String)

@Serializable
data class HostInfo(
    @SerialName("host_id") val hostId: String,
    @SerialName("host_name") val hostName: String,
    @SerialName("os_version") val osVersion: String = "",
    @SerialName("tether_version") val tetherVersion: String = "",
    val transport: String = "自建中继",
)

internal fun Session.confirmPermission(requested: PermissionMode?): Session {
    check(requested == null || permissionMode == requested) {
        "当前 Mac 端暂不支持或未确认单会话权限覆盖，未发送指令。请在主机页修改全局默认或切回「跟随主机默认」。"
    }
    return this
}

@Serializable
internal data class CreateSessionParams(
    @SerialName("workspace_id") val workspaceId: String,
    @SerialName("runner_id") val runnerId: String,
    val title: String,
    val model: String? = null,
    @SerialName("thinking_level") val thinkingLevel: String? = null,
    @SerialName("permission_mode") val permissionMode: PermissionMode? = null,
)
