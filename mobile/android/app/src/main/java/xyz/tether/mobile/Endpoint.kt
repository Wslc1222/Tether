package xyz.tether.mobile

import android.content.Context
import android.net.Uri
import android.os.SystemClock
import android.util.Log
import java.io.IOException
import java.util.UUID
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener

interface SessionEndpoint {
    val state: StateFlow<EndpointState>
    fun connect(host: SavedHost)
    fun disconnect()

    suspend fun listSessions(
        workspaceId: String? = null,
        filter: String = "all",
        query: String? = null,
        offset: Int = 0,
        limit: Int = 10,
        expectedHostKey: String? = null,
    ): SessionPage

    suspend fun createSession(
        workspaceId: String,
        runnerId: String,
        title: String,
        model: String? = null,
        thinkingLevel: String? = null,
        expectedHostKey: String? = null,
    ): Session

    suspend fun sendPrompt(
        sessionId: String,
        prompt: String,
        images: List<ImageAttachment> = emptyList(),
        expectedHostKey: String? = null,
    )

    suspend fun submitFollowUp(
        sessionId: String,
        prompt: String,
        images: List<ImageAttachment> = emptyList(),
        mode: String = "steer",
        expectedHostKey: String? = null,
    )

    suspend fun cancelSession(sessionId: String, expectedHostKey: String? = null): Boolean
    suspend fun respondApproval(
        sessionId: String,
        approvalId: String,
        optionId: String?,
        expectedHostKey: String? = null,
    )

    suspend fun answerQuestion(
        sessionId: String,
        questionId: String,
        answers: List<UserQuestionAnswer>?,
        expectedHostKey: String? = null,
    )

    suspend fun uploadImage(uri: Uri, expectedHostKey: String? = null): ImageAttachment
    suspend fun refreshAccounts(expectedHostKey: String? = null)
    suspend fun deleteSession(sessionId: String, expectedHostKey: String? = null)
    suspend fun openTimeline(sessionId: String, expectedHostKey: String? = null)
    suspend fun loadOlderTimeline(sessionId: String, expectedHostKey: String? = null)
    fun closeTimeline(sessionId: String, expectedHostKey: String? = null)
    suspend fun getPermissionMode(expectedHostKey: String? = null): PermissionMode
    suspend fun setPermissionMode(mode: PermissionMode, expectedHostKey: String? = null)
}

/** 将来的手机助手可在此接入本机能力。KSU 守护进程由独立适配器负责鉴权与 IPC。 */
interface LocalCapabilityBridge

enum class ConnectionPhase {
    DISCONNECTED, CONNECTING, HOST_OFFLINE, AUTHENTICATING, CONNECTED, RECONNECTING, ERROR,
}

data class EndpointState(
    val authentication: Long = 0,
    val sessionState: SessionState = SessionState(),
    val phase: ConnectionPhase = ConnectionPhase.DISCONNECTED,
    val hostKey: String? = null,
    val hostInfo: HostInfo? = null,
    val rttMs: Long? = null,
    val error: String? = null,
)

data class HostStatus(
    val online: Boolean? = null,
    val rttMs: Long? = null,
    val runnerIds: List<String> = emptyList(),
    val pendingCount: Int? = null,
    val runningCount: Int? = null,
    val sessionTotal: Int? = null,
)

internal data class HostEvent(val hostKey: String, val frame: AppFrame.Event)

class RelayMacEndpoint(
    context: Context,
    private val scope: CoroutineScope,
    private val deviceName: () -> String,
    private val reconnectEnabled: () -> Boolean,
) : SessionEndpoint {
    private val store = HostStore(context.applicationContext)
    private val resolver = context.applicationContext.contentResolver
    private val client = OkHttpClient.Builder()
        .connectTimeout(10, TimeUnit.SECONDS)
        .readTimeout(0, TimeUnit.MILLISECONDS)
        .followRedirects(false)
        .build()
    private val _state = MutableStateFlow(EndpointState())
    override val state = _state.asStateFlow()
    private val sessionPageRequests = SessionPageRequests(scope)
    internal val sessionPageLoads = sessionPageRequests.state
    private val _hosts = MutableStateFlow<List<SavedHost>>(emptyList())
    val hosts = _hosts.asStateFlow()
    private val _hostsLoaded = MutableStateFlow(false)
    val hostsLoaded = _hostsLoaded.asStateFlow()
    private val _storageError = MutableStateFlow<String?>(null)
    val storageError = _storageError.asStateFlow()
    private val _hostStatuses = MutableStateFlow<Map<String, HostStatus>>(emptyMap())
    val hostStatuses = _hostStatuses.asStateFlow()
    private val _liveEvents = MutableSharedFlow<HostEvent>()
    internal val liveEvents: SharedFlow<HostEvent> = _liveEvents.asSharedFlow()
    private val storageLock = Mutex()
    private val probeLock = Mutex()
    /** 连接、RPC 相关字段和状态更新均在主线程。 */
    private val requests = mutableMapOf<String, CompletableDeferred<JsonElement>>()
    private var connectionJob: Job? = null
    private var link: RelaySocket? = null
    private var generation = 0L
    private var authentication = 0L
    private var timelineGeneration = 0L

    init {
        scope.launch(Dispatchers.Main.immediate) {
            try {
                _hosts.value = withContext(Dispatchers.IO) { store.load() }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                _storageError.value = "无法解密已配对的主机"
            } finally {
                _hostsLoaded.value = true
            }
        }
    }

    suspend fun pair(pairing: PairingRequest): SavedHost = withContext(Dispatchers.Main.immediate) {
        hostsLoaded.first { it }
        check(_storageError.value == null) { "无法读取本机主机配置" }
        val deviceId = withContext(Dispatchers.IO) { store.deviceId }
        val socket = openRelay(pairing.relay, pairing.hostId, pairing.access)
        try {
            val paired = withTimeoutOrNull(15_000) {
                var result: AppFrame.Paired? = null
                while (result == null) {
                    when (val frame = socket.frames.receive()) {
                        is RelayFrame.HostStatus -> {
                            if (frame.hostId != pairing.hostId) continue
                            if (!frame.online) throw IOException("主机当前离线")
                            socket.send(AppFrame.Pair(pairing.code, deviceId, deviceName()))
                        }
                        is RelayFrame.Forward -> when (val frame = frame.payload) {
                            is AppFrame.Paired -> result = frame
                            is AppFrame.AuthError -> throw RemoteCallException(frame.code, frame.message)
                            else -> Unit
                        }
                        else -> Unit
                    }
                }
                result
            } ?: throw IOException("等待配对超时")
            check(paired.deviceId == deviceId && paired.hostInfo.hostId == pairing.hostId) {
                "配对响应与所选设备不一致"
            }
            val host = SavedHost(pairing.relay, pairing.hostId, pairing.access, paired.deviceToken, paired.hostInfo)
            persistHosts { it.filterNot { saved -> saved.key == host.key } + host }
            changeHostStatus(host.key) { it.copy(online = true) }
            host
        } finally {
            socket.close()
        }
    }

    suspend fun forgetHost(hostKey: String) = withContext(Dispatchers.Main.immediate) {
        persistHosts { it.filterNot { host -> host.key == hostKey } }
        if (_state.value.hostKey == hostKey) disconnect()
        _hostStatuses.value = _hostStatuses.value - hostKey
    }

    override fun connect(host: SavedHost) {
        if (_state.value.hostKey == host.key && _state.value.phase == ConnectionPhase.CONNECTED) return
        val ownGeneration = ++generation
        ++timelineGeneration
        connectionJob?.cancel()
        failRequests("主机连接已切换")
        _state.value = EndpointState(
            sessionState = _state.value.takeIf { it.hostKey == host.key }?.sessionState ?: SessionState(),
            phase = ConnectionPhase.CONNECTING,
            hostKey = host.key,
            hostInfo = host.hostInfo,
        )
        connectionJob = scope.launch(Dispatchers.Main.immediate) {
            var backoff = 1_000L
            while (isActive) {
                val failure = try {
                    runConnection(host, ownGeneration) { backoff = 1_000L }
                    IOException("中继连接已关闭")
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (error: Exception) {
                    error
                }
                if (ownGeneration != generation) return@launch
                val retry = (failure !is RemoteCallException || failure.code !in TERMINAL_ERRORS) &&
                    reconnectEnabled()
                changeHostStatus(host.key) { it.copy(online = null, rttMs = null) }
                _state.value = _state.value.copy(
                    phase = if (retry) ConnectionPhase.RECONNECTING else ConnectionPhase.ERROR,
                    rttMs = null,
                    error = failure.message ?: "中继连接失败",
                )
                if (!retry) break
                delay(backoff)
                backoff = (backoff * 2).coerceAtMost(30_000)
                if (!reconnectEnabled()) {
                    _state.value = _state.value.copy(phase = ConnectionPhase.ERROR)
                    break
                }
            }
        }
    }

    override fun disconnect() {
        ++generation
        ++timelineGeneration
        val hostKey = _state.value.hostKey
        connectionJob?.cancel()
        connectionJob = null
        link?.close()
        link = null
        failRequests("已断开主机连接")
        _state.value = EndpointState()
        hostKey?.let { changeHostStatus(it) { status -> status.copy(online = null, rttMs = null) } }
    }

    private suspend fun runConnection(host: SavedHost, ownGeneration: Long, onAuthenticated: () -> Unit) =
        coroutineScope {
            val deviceId = withContext(Dispatchers.IO) { store.deviceId }
            val socket = openRelay(host.relay, host.hostId, host.access)
            link = socket
            var sentPing: RelayPing? = null
            var authenticatingSince: Long? = null
            val heartbeat = launch {
                while (isActive) {
                    sentPing = socket.ping()
                    delay(15_000)
                    if (sentPing != null) {
                        socket.fail(IOException("中继心跳超时"))
                        break
                    }
                }
            }
            var handshake: Job? = launch {
                delay(12_000)
                socket.fail(IOException("等待主机状态超时"))
            }
            try {
                for (frame in socket.frames) {
                    when (frame) {
                        is RelayFrame.Ping -> socket.send(RelayFrame.Pong(frame.ts, System.currentTimeMillis()))
                        is RelayFrame.Pong -> {
                            val ping = sentPing?.takeIf { it.ts == frame.ts } ?: continue
                            sentPing = null
                            val rtt = SystemClock.elapsedRealtime() - ping.startedAt
                            _state.value = _state.value.copy(rttMs = rtt)
                            changeHostStatus(host.key) { it.copy(rttMs = rtt) }
                        }
                        is RelayFrame.HostStatus -> {
                            if (frame.hostId != host.hostId) continue
                            changeHostStatus(host.key) { it.copy(online = frame.online) }
                            if (!frame.online) {
                                handshake?.cancel()
                                authenticatingSince = null
                                failRequests("主机当前离线")
                                _state.value = _state.value.copy(phase = ConnectionPhase.HOST_OFFLINE, error = null)
                            } else if (authenticatingSince == null && _state.value.phase != ConnectionPhase.CONNECTED) {
                                handshake?.cancel()
                                val current = _state.value.sessionState
                                val since = current.latestSeq
                                authenticatingSince = since
                                _state.value = _state.value.copy(phase = ConnectionPhase.AUTHENTICATING, error = null)
                                socket.send(AppFrame.Hello(deviceId, host.deviceToken, since, streamId = current.streamId))
                                handshake = launch {
                                    delay(12_000)
                                    socket.fail(IOException("等待主机认证超时"))
                                }
                            }
                        }
                        is RelayFrame.Forward -> when (val payload = frame.payload) {
                            is AppFrame.Ok -> {
                                val since = authenticatingSince ?: continue
                                check(payload.hostInfo.hostId == host.hostId) { "认证响应与所选主机不一致" }
                                authenticatingSince = null
                                handshake?.cancel()
                                onAuthenticated()
                                val previous = _state.value.sessionState
                                val recovered = SessionReducer.authenticate(previous, payload, since)
                                if (recovered.snapshotGeneration != previous.snapshotGeneration) {
                                    sessionPageRequests.resetHost(host.key)
                                }
                                _state.value = _state.value.copy(
                                    authentication = ++authentication,
                                    phase = ConnectionPhase.CONNECTED,
                                    hostInfo = payload.hostInfo,
                                    sessionState = recovered,
                                    error = null,
                                )
                                publishHostState(host.key, recovered)
                                if (recovered.snapshotGeneration == previous.snapshotGeneration && recovered.latestSeq > since) {
                                    payload.missedEvents.forEach { _liveEvents.emit(HostEvent(host.key, it)) }
                                }
                            }
                            is AppFrame.AuthError -> throw RemoteCallException(payload.code, payload.message)
                            is AppFrame.RpcResponse -> {
                                val request = requests.remove(payload.id) ?: continue
                                if (payload.ok) request.complete(payload.result ?: JsonNull)
                                else request.completeExceptionally(RemoteCallException(
                                    payload.error?.code ?: "remote_error",
                                    payload.error?.message ?: "远程调用失败",
                                ))
                            }
                            is AppFrame.Event -> {
                                val current = _state.value.sessionState
                                if (_state.value.phase != ConnectionPhase.CONNECTED || !payload.acceptsAfter(current.latestSeq)) continue
                                val updated = SessionReducer.apply(current, payload)
                                _state.value = _state.value.copy(sessionState = updated)
                                if (current.runners != updated.runners || current.pendingCount != updated.pendingCount) {
                                    publishHostState(host.key, updated)
                                }
                                _liveEvents.emit(HostEvent(host.key, payload))
                            }
                            else -> Unit
                        }
                        else -> Unit
                    }
                }
            } finally {
                handshake?.cancel()
                heartbeat.cancel()
                if (ownGeneration == generation) {
                    link = null
                    failRequests("中继连接已断开")
                }
                socket.close()
            }
        }

    suspend fun refreshHostStatuses() = withContext(Dispatchers.Main.immediate) {
        if (!probeLock.tryLock()) return@withContext
        try {
            val savedHosts = _hosts.value
            val deviceId = withContext(Dispatchers.IO) { store.deviceId }
            for (host in savedHosts) {
                if (watching(host.key)) continue
                val previous = _hostStatuses.value[host.key] ?: HostStatus()
                val updated = probeHost(host, previous, deviceId)
                if (!watching(host.key) && _hosts.value.any { it.key == host.key }) {
                    _hostStatuses.value = _hostStatuses.value + (host.key to updated)
                }
            }
        } finally {
            probeLock.unlock()
        }
    }

    private fun watching(hostKey: String) = _state.value.hostKey == hostKey && connectionJob?.isActive == true

    private suspend fun probeHost(host: SavedHost, previous: HostStatus, deviceId: String): HostStatus {
        val socket = openRelay(host.relay, host.hostId, host.access)
        var status = previous.copy(online = null, rttMs = null)
        var snapshotReceived = false
        var legacy = false
        try {
            val ping = socket.ping()
            withTimeoutOrNull(4_000) {
                while (status.online == null || status.rttMs == null || (status.online == true && !snapshotReceived)) {
                    when (val frame = socket.frames.receive()) {
                        is RelayFrame.HostStatus -> {
                            if (frame.hostId != host.hostId) continue
                            status = status.copy(online = frame.online)
                            if (frame.online && !snapshotReceived) {
                                socket.send(if (legacy) AppFrame.Hello(deviceId, host.deviceToken, 0) else AppFrame.Probe(deviceId, host.deviceToken))
                            }
                        }
                        is RelayFrame.Pong -> if (frame.ts == ping.ts) {
                            status = status.copy(rttMs = SystemClock.elapsedRealtime() - ping.startedAt)
                        }
                        is RelayFrame.Forward -> when (val payload = frame.payload) {
                            is AppFrame.ProbeOk -> if (payload.hostInfo.hostId == host.hostId) {
                                status = status.copy(
                                    runnerIds = payload.runnerIds,
                                    pendingCount = payload.pendingCount,
                                    runningCount = payload.runningCount,
                                    sessionTotal = payload.sessionTotal,
                                )
                                snapshotReceived = true
                            }
                            is AppFrame.Ok -> if (payload.hostInfo.hostId == host.hostId) {
                                val summary = SessionReducer.replaceSnapshot(SessionState(), payload.snapshot, payload.latestSeq)
                                status = status.copy(
                                    runnerIds = summary.runners.filter { it.available }.map { it.id },
                                    pendingCount = summary.pendingCount,
                                    runningCount = summary.workspaces.sumOf { summary.activity(it.id).running },
                                    sessionTotal = summary.totalSessions,
                                )
                                snapshotReceived = true
                            }
                            is AppFrame.AuthError -> if (!legacy && payload.code == "invalid_frame") {
                                legacy = true
                                socket.send(AppFrame.Hello(deviceId, host.deviceToken, 0))
                            } else snapshotReceived = true
                            else -> Unit
                        }
                        else -> Unit
                    }
                }
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: IOException) {
            // 已收到的 RTS/在线状态在认证失败时仍可展示。
        } finally {
            socket.close()
        }
        return status
    }

    private fun publishHostState(key: String, sessionState: SessionState) = changeHostStatus(key) {
        it.copy(
            online = true,
            runnerIds = sessionState.runners.filter { runner -> runner.available }.map { runner -> runner.id },
            pendingCount = sessionState.pendingCount,
        )
    }

    private fun changeHostStatus(key: String, transform: (HostStatus) -> HostStatus) {
        val current = _hostStatuses.value
        _hostStatuses.value = current + (key to transform(current[key] ?: HostStatus()))
    }

    private suspend fun persistHosts(transform: (List<SavedHost>) -> List<SavedHost>) {
        hostsLoaded.first { it }
        check(_storageError.value == null) { "无法读取本机主机配置" }
        storageLock.withLock {
            val updated = transform(_hosts.value)
            withContext(Dispatchers.IO) { store.save(updated) }
            _hosts.value = updated
        }
    }

    private fun failRequests(message: String) {
        requests.values.forEach { it.completeExceptionally(IOException(message)) }
        requests.clear()
    }

    private fun openRelay(relay: String, hostId: String, access: String?): RelaySocket {
        val url = relay.replaceFirst(Regex("^ws"), "http").toHttpUrl().newBuilder()
            .encodedPath("/ws/client")
            .addQueryParameter("host_id", hostId)
            .build()
        val request = Request.Builder().url(url).apply {
            access?.let { header("Authorization", "Bearer $it") }
        }.build()
        return RelaySocket(client, request)
    }

    private companion object {
        val TERMINAL_ERRORS = setOf("invalid_device_token", "invalid_token", "unauthorized", "relay_access_denied")
    }

    override suspend fun listSessions(
        workspaceId: String?,
        filter: String,
        query: String?,
        offset: Int,
        limit: Int,
        expectedHostKey: String?,
    ): SessionPage = withContext(Dispatchers.Main.immediate) {
        val hostKey = requireConnected(expectedHostKey)
        val selection = SessionFilter.entries.first { it.wire == filter }
        require(offset >= 0)
        val search = query?.trim()?.takeIf(String::isNotEmpty)
        try {
            val response = rpc("mobile.list_sessions", hostKey, buildJsonObject {
                workspaceId?.let { put("workspace_id", it) }
                put("filter", filter)
                search?.let { put("query", it) }
                put("offset", offset)
                put("limit", limit.coerceIn(1, MAX_SESSION_PAGE_SIZE))
            })
            WireJson.decodeFromJsonElement<SessionPage>(response)
        } catch (error: RemoteCallException) {
            if (error.code != "not_found" || _state.value.sessionState.sessionTotal != null) throw error
            _state.value.sessionState.localSessionPage(workspaceId, selection, search, offset, limit)
        }
    }

    internal fun requestSessionPage(hostKey: String, key: SessionPageKey, load: SessionPageLoad = SessionPageLoad.Initial) {
        val revision = _state.value.sessionState.listRevision
        sessionPageRequests.launch(SessionPageRequestKey(hostKey, key), revision) {
            requireConnected(hostKey)
            val initial = _state.value.sessionState
            val window = initial.sessionPage(key)
            if (load == SessionPageLoad.Initial && window != null) return@launch
            if (load == SessionPageLoad.Refresh && !initial.needsSessionPageRefresh(key)) return@launch
            val seedCount = if (window == null) key.workspaceId?.let { initial.workspaceSeed(it, key.filter).size } ?: 0 else 0
            val page = loadSessionWindow(key, window, seedCount, load, { _state.value.sessionState.listRevision }) { offset, limit ->
                listSessions(key.workspaceId, key.filter.wire, key.query, offset, limit, hostKey)
            }
            val current = _state.value
            check(current.hostKey == hostKey && current.sessionState.snapshotGeneration == initial.snapshotGeneration) {
                "主机列表已重新同步，请重试"
            }
            if (key.workspaceId == null || current.sessionState.workspaces.any { it.id == key.workspaceId }) {
                _state.value = current.copy(sessionState = SessionReducer.mergeSessionPage(current.sessionState, page, key))
            }
        }
    }

    internal suspend fun newestSession(hostKey: String): Session? = withContext(Dispatchers.Main.immediate) {
        requireConnected(hostKey)
        val selected = newestHomeSession(_state.value.sessionState) { workspaceId, offset ->
            listSessions(workspaceId = workspaceId, offset = offset, limit = MAX_SESSION_PAGE_SIZE, expectedHostKey = hostKey)
        } ?: return@withContext null
        val current = _state.value
        val page = SessionPage(listOf(selected), 1, 0, 1, false)
        _state.value = current.copy(sessionState = SessionReducer.mergeSessionPage(current.sessionState, page))
        selected
    }

    internal suspend fun findSession(sessionId: String, expectedHostKey: String): Session? = withContext(Dispatchers.Main.immediate) {
        requireConnected(expectedHostKey)
        _state.value.sessionState.sessions[sessionId]?.let { return@withContext it }
        val result = try {
            rpc("core.get_session", expectedHostKey, buildJsonObject { put("session_id", sessionId) })
        } catch (error: RemoteCallException) {
            if (error.code != "not_found" && error.code != "session_not_found") throw error
            return@withContext null
        }
        if (result == JsonNull) return@withContext null
        val session = WireJson.decodeFromJsonElement<Session>(result)
        val usage = if (session.usage == null && _state.value.sessionState.usages[sessionId] == null) {
            WireJson.decodeFromJsonElement<SessionUsage?>(rpc("core.session_usage", expectedHostKey,
                buildJsonObject { put("session_id", sessionId) }))
        } else session.usage
        val current = _state.value
        val page = SessionPage(listOf(session.copy(usage = usage)), 1, 0, 1, false)
        _state.value = current.copy(sessionState = SessionReducer.mergeSessionPage(current.sessionState, page))
        session
    }

    override suspend fun createSession(
        workspaceId: String,
        runnerId: String,
        title: String,
        model: String?,
        thinkingLevel: String?,
        expectedHostKey: String?,
    ): Session = withContext(Dispatchers.Main.immediate) {
        val result = rpc("core.create_session", expectedHostKey, buildJsonObject {
            put("workspace_id", workspaceId)
            put("runner_id", runnerId)
            put("title", title)
            model?.let { put("model", it) }
            thinkingLevel?.let { put("thinking_level", it) }
        })
        val session = WireJson.decodeFromJsonElement<Session>(result)
        // The event may arrive before the RPC result, with a more recent revision.
        val current = _state.value.sessionState
        if (session.id !in current.sessions) {
            _state.value = _state.value.copy(sessionState = SessionReducer.upsertLiveSession(current, session))
        }
        session
    }

    override suspend fun sendPrompt(sessionId: String, prompt: String, images: List<ImageAttachment>, expectedHostKey: String?) {
        rpc("core.send_prompt", expectedHostKey, buildJsonObject {
            put("session_id", sessionId)
            put("prompt", prompt)
            if (images.isNotEmpty()) put("images", WireJson.encodeToJsonElement(images))
        })
    }

    override suspend fun submitFollowUp(
        sessionId: String,
        prompt: String,
        images: List<ImageAttachment>,
        mode: String,
        expectedHostKey: String?,
    ) {
        rpc("core.submit_follow_up", expectedHostKey, buildJsonObject {
            put("session_id", sessionId)
            put("prompt", prompt)
            put("mode", mode)
            if (images.isNotEmpty()) put("images", WireJson.encodeToJsonElement(images))
        })
    }

    override suspend fun cancelSession(sessionId: String, expectedHostKey: String?): Boolean =
        rpc("core.cancel_session", expectedHostKey, buildJsonObject { put("session_id", sessionId) })
            .jsonObject.getValue("cancelled").jsonPrimitive.boolean

    override suspend fun deleteSession(sessionId: String, expectedHostKey: String?) {
        rpc("core.delete_session", expectedHostKey, buildJsonObject { put("session_id", sessionId) })
    }

    override suspend fun respondApproval(sessionId: String, approvalId: String, optionId: String?, expectedHostKey: String?) {
        rpc("core.respond_approval", expectedHostKey, buildJsonObject {
            put("session_id", sessionId)
            put("approval_id", approvalId)
            put("option_id", optionId?.let(::JsonPrimitive) ?: JsonNull)
        })
    }

    override suspend fun answerQuestion(
        sessionId: String,
        questionId: String,
        answers: List<UserQuestionAnswer>?,
        expectedHostKey: String?,
    ) {
        rpc("core.answer_question", expectedHostKey, buildJsonObject {
            put("session_id", sessionId)
            put("question_id", questionId)
            put("answers", answers?.let { WireJson.encodeToJsonElement(it) } ?: JsonNull)
        })
    }

    override suspend fun uploadImage(uri: Uri, expectedHostKey: String?): ImageAttachment {
        val hostKey = withContext(Dispatchers.Main.immediate) { requireConnected(expectedHostKey) }
        val data = encodeUploadImage(resolver, uri)
        val uploaded = rpc("mobile.upload_image", hostKey, buildJsonObject {
            put("filename", "screenshot-${UUID.randomUUID()}.jpg")
            put("mime_type", "image/jpeg")
            put("data_base64", data)
        })
        return WireJson.decodeFromJsonElement<ImageAttachment>(uploaded)
    }

    override suspend fun refreshAccounts(expectedHostKey: String?) = withContext(Dispatchers.Main.immediate) {
        val hostKey = requireConnected(expectedHostKey)
        val runnerIds = _state.value.sessionState.runners.filter(RunnerInfo::available).map(RunnerInfo::id)
        for (runnerId in runnerIds) {
            rpc("core.refresh_account", hostKey, buildJsonObject { put("runner_id", runnerId) })
        }
        val value = rpc("core.list_accounts", hostKey)
        val accounts = WireJson.decodeFromJsonElement<List<RunnerAccountInfo>>(value)
        _state.value = _state.value.copy(sessionState = _state.value.sessionState.copy(accounts = accounts))
    }

    suspend fun refreshBots(expectedHostKey: String? = null) = withContext(Dispatchers.Main.immediate) {
        val hostKey = requireConnected(expectedHostKey)
        val botList = fetchBotList { method -> rpc(method, hostKey) }
        _state.value = _state.value.copy(sessionState = _state.value.sessionState.copy(
            bots = botList.bots,
            botStatuses = botList.statuses,
        ))
    }

    override suspend fun getPermissionMode(expectedHostKey: String?): PermissionMode = withContext(Dispatchers.Main.immediate) {
        val value = rpc("core.get_permission_mode", expectedHostKey)
        // 裸枚举没有字段默认值，按权限事件的格式解码以兼容未知模式。
        val mode = WireJson.decodeFromJsonElement<PermissionModeUpdated>(buildJsonObject { put("mode", value) }).mode
        _state.value = _state.value.copy(sessionState = _state.value.sessionState.copy(permissionMode = mode))
        mode
    }

    override suspend fun setPermissionMode(mode: PermissionMode, expectedHostKey: String?) = withContext(Dispatchers.Main.immediate) {
        val value = rpc("core.set_permission_mode", expectedHostKey, buildJsonObject {
            put("mode", WireJson.encodeToJsonElement(mode))
        })
        val applied = WireJson.decodeFromJsonElement<PermissionModeUpdated>(value).mode
        _state.value = _state.value.copy(sessionState = _state.value.sessionState.copy(permissionMode = applied))
    }

    override suspend fun openTimeline(sessionId: String, expectedHostKey: String?) = withContext(Dispatchers.Main.immediate) {
        val hostKey = requireConnected(expectedHostKey)
        val ownRequest = ++timelineGeneration
        val current = _state.value.sessionState
        if (current.timeline?.sessionId != sessionId) {
            _state.value = _state.value.copy(sessionState = current.copy(timeline = TimelineWindow(sessionId, historyLoaded = false)))
        }
        val response = rpc("core.list_session_events", hostKey, buildJsonObject {
            put("session_id", sessionId)
            put("limit", TIMELINE_WINDOW_SIZE)
        })
        val page = withContext(Dispatchers.Default) { decodeTimelineWindow(response, sessionId) }
        val latest = _state.value.sessionState
        if (timelineGeneration == ownRequest && latest.snapshotGeneration == current.snapshotGeneration && latest.timeline?.sessionId == sessionId) {
            _state.value = _state.value.copy(sessionState = latest.copy(
                timeline = SessionReducer.mergeNewestTimeline(latest.timeline, page),
            ))
        }
    }

    override suspend fun loadOlderTimeline(sessionId: String, expectedHostKey: String?) = withContext(Dispatchers.Main.immediate) {
        val hostKey = requireConnected(expectedHostKey)
        val current = _state.value.sessionState
        val window = current.timeline ?: return@withContext
        if (window.sessionId != sessionId || !window.hasOlder) return@withContext
        val before = window.events.firstOrNull()?.id ?: return@withContext
        val ownRequest = ++timelineGeneration
        val response = rpc("core.list_session_events", hostKey, buildJsonObject {
            put("session_id", sessionId)
            put("before_id", before)
            put("limit", TIMELINE_WINDOW_SIZE)
        })
        val page = withContext(Dispatchers.Default) { decodeTimelineWindow(response, sessionId, before) }
        val latest = _state.value.sessionState
        val timeline = latest.timeline
        if (timelineGeneration == ownRequest && latest.snapshotGeneration == current.snapshotGeneration && timeline?.sessionId == sessionId) {
            _state.value = _state.value.copy(sessionState = latest.copy(timeline = SessionReducer.prependTimeline(timeline, page)))
        }
    }

    override fun closeTimeline(sessionId: String, expectedHostKey: String?) {
        val connection = _state.value
        if (expectedHostKey != null && expectedHostKey != connection.hostKey) return
        if (connection.sessionState.timeline?.sessionId != sessionId) return
        ++timelineGeneration
        _state.value = connection.copy(sessionState = connection.sessionState.copy(timeline = null))
    }

    private fun requireConnected(expectedHostKey: String?): String {
        val connection = _state.value
        val key = connection.hostKey
        check(key != null && connection.phase == ConnectionPhase.CONNECTED) { "请先连接主机" }
        check(expectedHostKey == null || key == expectedHostKey) { "当前连接的主机已切换" }
        return key
    }

    // 定向事件没有 Feed 序号，浮层在首个槽位挂载前也要能消费这些指令。
    internal fun consumeSurfaces(host: String?, count: Int) {
        val current = _state.value
        if (current.hostKey != host) return
        val state = current.sessionState
        _state.value = current.copy(sessionState = state.copy(pendingSurfaces = state.pendingSurfaces.drop(count)))
    }

    internal suspend fun refreshPlugins(host: String?) {
        val data = rpc("plugins.list", host).jsonObject
        val plugins = WireJson.decodeFromJsonElement<List<PluginSummary>>(data.arr("plugins"))
        val current = _state.value
        _state.value = current.copy(sessionState = current.sessionState.withPlugins(plugins))
    }

    internal suspend fun loadPluginViews(host: String?, slot: PluginSlot) {
        val initial = _state.value.sessionState
        val before = initial.pluginViews[slot]
        val result = rpc("plugins.get_views", host, buildJsonObject {
            put("plugin_id", slot.id)
            put("slots", JsonArray(listOf(JsonPrimitive(slot.slot))))
            put("ensure_started", true)
        }).jsonObject
        val state = _state.value.sessionState
        if (initial.pluginRun(slot.id) != state.pluginRun(slot.id)) return
        val root = result.obj("views")?.obj(slot.slot)
        val views = if (root != null && before === state.pluginViews[slot])
            state.pluginViews + (slot to root) else state.pluginViews
        _state.value = _state.value.copy(sessionState = state.copy(pluginViews = views,
            plugins = state.plugins.map { p -> if (p.id != slot.id) p else p.copy(
                railBadge = if ("rail_badge" in result) result.obj("rail_badge") else p.railBadge,
                headerBadges = result.obj("header_badges") ?: p.headerBadges,
                statusItems = result["status_items"] as? JsonArray ?: p.statusItems,
            ) }))
    }

    internal suspend fun rpc(
        method: String,
        expectedHostKey: String?,
        params: JsonObject = buildJsonObject {},
    ): JsonElement = withContext(Dispatchers.Main.immediate) {
        val hostKey = requireConnected(expectedHostKey)
        val socket = checkNotNull(link) { "中继连接已断开" }
        val id = UUID.randomUUID().toString()
        val request = AppFrame.RpcRequest(id, method, params)
        // 保持挂载和卸载的发出顺序，避免后台编码调度颠倒同一视口的操作。
        val frame = RelayFrame.Forward(request)
        val text = if (method == "plugins.set_slot_visible" || method == "plugins.webview_activate") {
            WireJson.encodeToString<RelayFrame>(frame)
        } else withContext(Dispatchers.Default) { WireJson.encodeToString<RelayFrame>(frame) }
        requireConnected(hostKey)
        check(link === socket) { "中继连接已切换" }
        val response = CompletableDeferred<JsonElement>()
        requests[id] = response
        try {
            socket.send(text)
            val result = withTimeoutOrNull(45_000) { response.await() }
                ?: throw IOException("主机响应超时")
            requireConnected(hostKey)
            check(link === socket) { "中继连接已切换" }
            result
        } finally {
            requests.remove(id)
        }
    }
}

internal suspend fun fetchBotList(rpc: suspend (String) -> JsonElement): BotList {
    val result = try {
        rpc("bots.list")
    } catch (error: RemoteCallException) {
        when (error.code) {
            "not_found", "method_not_found", "unknown_method" -> rpc("brains.list")
            else -> throw error
        }
    }
    return WireJson.decodeFromJsonElement<BotList>(result)
}

internal class RemoteCallException(val code: String, message: String) : IOException(message)

private data class RelayPing(val ts: Long, val startedAt: Long)

private class RelaySocket(client: OkHttpClient, request: Request) {
    val frames = Channel<RelayFrame>(32)
    private val socket = client.newWebSocket(request, object : WebSocketListener() {
        override fun onMessage(webSocket: WebSocket, text: String) {
            if (text.length > 9 * 1024 * 1024) {
                frames.close(IOException("中继消息超过大小上限"))
                webSocket.cancel()
                return
            }
            val frame = try {
                WireJson.decodeFromString<RelayFrame>(text)
            } catch (error: IllegalArgumentException) {
                Log.w("RelaySocket", "中继帧解码失败 (${error.javaClass.simpleName})")
                frames.close(IOException("中继返回了无法识别的协议帧"))
                webSocket.cancel()
                return
            }
            if (frame is RelayFrame.Ping) {
                webSocket.send(WireJson.encodeToString<RelayFrame>(RelayFrame.Pong(frame.ts, System.currentTimeMillis())))
            } else if (frames.trySend(frame).isFailure) {
                frames.close(IOException("实时事件积压，正在重新同步"))
                webSocket.cancel()
            }
        }

        override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
            webSocket.close(1000, null)
            frames.close()
        }

        override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
            frames.close()
        }

        override fun onFailure(webSocket: WebSocket, error: Throwable, response: Response?) {
            val exception = when (response?.code) {
                401, 403 -> RemoteCallException("relay_access_denied", "中继拒绝访问，请检查访问令牌")
                null -> when (error) {
                    is javax.net.ssl.SSLException -> IOException("中继 TLS 验证失败")
                    is java.net.UnknownHostException -> IOException("无法解析中继域名")
                    else -> IOException("无法连接中继")
                }
                else -> IOException("中继握手失败（HTTP ${response.code}）")
            }
            frames.close(exception)
        }
    })

    fun send(text: String) {
        if (!socket.send(text)) throw IOException("中继连接已关闭")
    }

    fun send(frame: RelayFrame) = send(WireJson.encodeToString<RelayFrame>(frame))
    fun send(payload: AppFrame) = send(RelayFrame.Forward(payload))

    fun ping(): RelayPing {
        val ping = RelayPing(System.currentTimeMillis(), SystemClock.elapsedRealtime())
        send(RelayFrame.Ping(ping.ts))
        return ping
    }

    fun fail(failure: IOException) {
        frames.close(failure)
        socket.cancel()
    }

    fun close() {
        frames.cancel()
        socket.cancel()
    }
}
