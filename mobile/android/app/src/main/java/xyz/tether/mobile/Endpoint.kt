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
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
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
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.put
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.OkHttpClient
import okhttp3.Request

interface SessionEndpoint {
    val state: StateFlow<EndpointState>
    fun connect(host: SavedHost, force: Boolean = false)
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
        permissionMode: PermissionMode? = null,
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
    val route: RouteState = RouteState.DISCONNECTED,
    val sessionState: SessionState = SessionState(),
    val phase: ConnectionPhase = ConnectionPhase.DISCONNECTED,
    val hostKey: String? = null,
    val hostInfo: HostInfo? = null,
    val rttMs: Long? = null,
    val error: String? = null,
    val reconnecting: Boolean = false,
) {
    internal fun reuse(id: String, force: Boolean) = !force && hostKey == id && when (phase) {
        ConnectionPhase.CONNECTED, ConnectionPhase.CONNECTING, ConnectionPhase.AUTHENTICATING,
        ConnectionPhase.RECONNECTING -> true
        else -> false
    }
}

data class HostStatus(
    val online: Boolean? = null,
    val transport: String? = null,
    val warning: String? = null,
    val rttMs: Long? = null,
    val runnerIds: List<String> = emptyList(),
    val pendingCount: Int? = null,
    val runningCount: Int? = null,
    val sessionTotal: Int? = null,
)

internal data class HostEvent(val hostKey: String, val frame: AppFrame.Event)

/** 每条连接最多一个快照请求。读循环必须继续处理 RPC 响应和实时视口事件。 */
internal class SnapshotSync {
    private var job: Job? = null
    private var response: Pair<String, CompletableDeferred<Unit>>? = null
    private var invalidatedAgain = false
    private var requiredSeq = 0L
    val pending get() = job?.isActive == true

    suspend fun awaitApplied(id: String) {
        // 只等待本次响应处理完毕。退避及补拉期间，读循环还要交付下一次 RPC 响应。
        response?.takeIf { it.first == id }?.second?.await()
    }

    fun cancel() {
        response = null
        job?.cancel()
        requiredSeq = 0L
    }

    fun refresh(
        scope: CoroutineScope, event: AppFrame.Event, trace: (ConnReason) -> Unit,
        fetch: suspend (String, String) -> JsonElement, current: () -> SessionState, publish: (SessionState) -> Unit,
    ) {
        requiredSeq = maxOf(requiredSeq, event.seq)
        if (pending) {
            if (event.isSnapshotInvalidated) invalidatedAgain = true
            return
        }
        trace(if (event.isSnapshotInvalidated) ConnReason.SNAPSHOT_INVALIDATED else ConnReason.SEQ_GAP)
        job = scope.launch {
            var retries = 0
            while (isActive) {
                invalidatedAgain = false
                val requestedSeq = requiredSeq
                val id = UUID.randomUUID().toString()
                val applied = CompletableDeferred<Unit>()
                response = id to applied
                try {
                    val result = fetch("mobile.get_snapshot", id).jsonObject
                    val latest = result.getValue("latest_seq").jsonPrimitive.long
                    val stream = result["stream_id"]?.jsonPrimitive?.contentOrNull
                    val cursor = current()
                    // 请求发出后才发现的新缺口，若当前流的回包尚未覆盖它，合并补拉一次。
                    if (!stream.isNullOrBlank() && stream == cursor.streamId && requiredSeq > requestedSeq &&
                        latest >= maxOf(cursor.latestSeq, requestedSeq) && latest < requiredSeq) continue
                    // 新流可重置旧游标，但仍须覆盖请求期间观察到的最大缺口。
                    if (stream.isNullOrBlank() || latest < requiredSeq ||
                        (stream == cursor.streamId && latest < cursor.latestSeq)) {
                        throw LinkFailure(ConnReason.SNAPSHOT_FAILED, "快照未追平，正在重新同步")
                    }
                    if (invalidatedAgain) continue
                    val snapshot = withContext(Dispatchers.Default) { WireJson.decodeFromJsonElement<Snapshot>(result) }
                    ensureActive()
                    val previous = current()
                    requiredSeq = 0L
                    publish(SessionReducer.replaceSnapshot(previous, snapshot, latest, stream).copy(
                        pendingSurfaces = previous.pendingSurfaces,
                        recentCompletions = previous.recentCompletions,
                    ))
                    return@launch
                } catch (error: RemoteCallException) {
                    if (error.code != "unavailable") throw error
                    trace(ConnReason.SNAPSHOT_UNAVAILABLE)
                    if (retries >= 2) throw LinkFailure(ConnReason.SNAPSHOT_FAILED, "主机快照暂不可用，正在重新同步")
                } finally {
                    response = null
                    applied.complete(Unit)
                }
                retries++
                delay(1_500L * retries)
            }
        }
    }
}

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
    // 通知、历史与插件共用有序流。缓冲满时挂起，网络回调仍可独立接收心跳。
    private val _liveEvents = MutableSharedFlow<HostEvent>(extraBufferCapacity = 8)
    internal val liveEvents: SharedFlow<HostEvent> = _liveEvents.asSharedFlow()
    private val storageLock = Mutex()
    private val probeLock = Mutex()
    /** 连接、RPC 相关字段和状态更新均在主线程。 */
    private val probes = LanProbes()
    private val discovery = LanDiscovery(context.applicationContext, scope, ::onLanChange)

    private fun onLanChange(source: ProbeTrigger, id: String?) {
        probes.signal(source, id, _state.value.hostKey)
        if (source == ProbeTrigger.NETWORK && discovery.network == null) {
            val original = activeLink?.takeIf { it.address != null } ?: return
            val lostAt = discovery.networkGeneration
            scope.launch {
                if (awaitWifiLoss(original, lostAt, { activeLink }, { discovery.networkGeneration },
                        { discovery.network != null })) original.failLan()
            }
        }
    }

    internal val nearby = discovery.nearby
    internal fun foreground(visible: Boolean) = discovery.foreground(visible)
    internal suspend fun acceptInvites(context: Context, offer: (LanMac) -> Boolean) {
        val id = withContext(Dispatchers.IO) { store.deviceId }
        listenForInvites(context, id, deviceName(), offer)
    }
    private var connectionJob: Job? = null
    private var activeLink: HostLink? = null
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
            val previous = saved(pairing.hostId)
            val host = (previous ?: SavedHost(pairing.relay, pairing.hostId, pairing.access, paired.deviceToken, paired.hostInfo))
                .copy(relay = pairing.relay, access = pairing.access, relaySource = RelayConfigSource.MANUAL,
                    deviceToken = paired.deviceToken, hostInfo = paired.hostInfo)
                .syncRelay(paired.relayConfig, socket.trusted)
            persistHosts { it.filterNot { saved -> saved.key == host.key } + host }
            if (_state.value.hostKey == host.key) disconnect()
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

    private fun saved(id: String) = _hosts.value.firstOrNull { it.hostId == id }

    private suspend fun openLan(id: String, invitation: LanMac? = null): HostLink {
        val old = saved(id)
        val cached = if (invitation == null) old?.lastLanHost?.let { ip -> old.lastLanPort?.let { LanAddress(ip, it) } } else null
        val pin = old?.lanCertFingerprint
        check(invitation != null || pin != null) { "尚未验证局域网证书" }
        var opened: HostLink? = null
        var ready = false
        try {
            return dialLan(candidates = {
                if (discovery.network == null) throw IOException("未连接 Wi-Fi")
                val mac = invitation ?: nearby.value[id] ?: if (cached == null) {
                    nearby.map { it[id] }.filterNotNull().first()
                } else null
                discovery.candidates(mac, cached)
            }) { candidate ->
                val address = candidate.address
                val tls = LanTls(pin, invitation?.prefix)
                val url = okhttp3.HttpUrl.Builder().scheme("https").host(address.ip).port(address.port)
                    .encodedPath("/ws/lan").build()
                val socket = HostLink(tls.client(candidate.network.socketFactory), Request.Builder().url(url).build(), address, tls)
                opened = socket
                var accepted = false
                try {
                    val status = socket.frames.receive() as? RelayFrame.HostStatus
                    if (status?.hostId != id || !status.online || !discovery.valid(candidate)) {
                        throw IOException("局域网主机身份不符或离线")
                    }
                    accepted = true
                    socket
                } finally {
                    if (!accepted) {
                        socket.close()
                        opened = null
                    }
                }
            }.also { ready = true }
        } finally {
            if (!ready) opened?.close()
        }
    }

    internal suspend fun pairLan(mac: LanMac, fromHost: Boolean, pending: (String) -> Unit): SavedHost =
        withContext(Dispatchers.Main.immediate) {
            hostsLoaded.first { it }
            check(_storageError.value == null) { "无法读取本机主机配置" }
            val id = mac.info.hostId
            val deviceId = withContext(Dispatchers.IO) { store.deviceId }
            val socket = openLan(id, mac)
            try {
                val fp = checkNotNull(socket.tls?.fingerprint)
                val nonce = lanNonce()
                socket.send(AppFrame.LanRequest(deviceId, deviceName(), nonce, if (fromHost) "host" else "phone"))
                val paired = withTimeoutOrNull(65_000) {
                    var paired: AppFrame.Paired? = null
                    var waiting = false
                    while (paired == null) {
                        when (val frame = socket.payload()) {
                            is AppFrame.LanPending -> {
                                waiting = true
                                pending(lanSas(fp, id, deviceId, nonce))
                            }
                            is AppFrame.Paired -> {
                                check(waiting) { "主机未发起确认码核对" }
                                paired = frame
                            }
                            else -> Unit
                        }
                    }
                    paired
                } ?: throw IOException("验证请求已过期，请重新发起")
                paired.verifyLanPairing(deviceId, id, fp)
                val prior = saved(id)
                check(prior?.lanCertFingerprint == null || prior.lanCertFingerprint == fp) { PIN_WARNING }
                val host = (prior ?: SavedHost(hostId = id, deviceToken = paired.deviceToken, hostInfo = paired.hostInfo))
                    .copy(deviceToken = paired.deviceToken, hostInfo = paired.hostInfo.copy(transport = LAN_TRANSPORT),
                        lanCertFingerprint = fp, lastLanHost = socket.address?.ip, lastLanPort = socket.address?.port)
                    .syncRelay(paired.relayConfig, trusted = true)
                persistHosts { it.filterNot { entry -> entry.key == id } + host }
                if (_state.value.hostKey == id) disconnect()
                host
            } finally {
                socket.close()
            }
        }

    override fun connect(host: SavedHost, force: Boolean) {
        val id = host.hostId
        if (_state.value.reuse(id, force)) return
        val ownGeneration = ++generation
        ++timelineGeneration
        connectionJob?.cancel()
        activeLink?.close()
        activeLink = null
        _state.value = EndpointState(
            sessionState = _state.value.takeIf { it.hostKey == id }?.sessionState ?: SessionState(),
            phase = ConnectionPhase.CONNECTING,
            hostKey = id,
            hostInfo = host.hostInfo,
        )
        connectionJob = scope.launch(Dispatchers.Main.immediate) {
            var backoff = 1_000L
            var fallback = false
            val fastRetry = LanRetry()
            var firstDisconnectReason: ConnReason? = null
            while (isActive) {
                probes.reset()
                var lan = !fallback && canProbeLan(saved(id), discovery.network != null)
                val startedAt = SystemClock.elapsedRealtime()
                var activeSince: Long? = null
                fun trace(reason: ConnReason) {
                    val route = if (lan) "lan" else "relay"
                    Log.i("TetherConn", "generation=$ownGeneration route=$route reason=${reason.name.lowercase()} " +
                        "first=${firstDisconnectReason?.name?.lowercase()} elapsed_ms=${SystemClock.elapsedRealtime() - startedAt}")
                }
                val failure = try {
                    val deviceId = withContext(Dispatchers.IO) { store.deviceId }
                    _state.value = _state.value.copy(route = if (lan) RouteState.LAN_PROBING else RouteState.RELAY_CONNECTING)
                    val socket = if (lan) openLan(id) else {
                        val latest = checkNotNull(saved(id))
                        openRelay(latest.relay ?: throw IOException("等待局域网连接，尚未配置中继"), id, latest.access)
                    }
                    runConnection(id, deviceId, socket, onSwitchToLan = {
                        lan = true
                        activeSince = null
                    }) {
                        backoff = 1_000L
                        activeSince = SystemClock.elapsedRealtime()
                        trace(ConnReason.CONNECTED)
                        activeLink?.trace(ConnReason.CONNECTED)
                    }
                    IOException("主机连接已关闭")
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (error: Exception) {
                    error
                }
                if (ownGeneration != generation) return@launch
                val code = (failure as? RemoteCallException)?.code
                if (code == "lan_pin_mismatch") warnPin(id)
                val recovery = recoveryAfter(code, lan, saved(id), reconnectEnabled())
                val reason = when (code) {
                    "lan_pin_mismatch" -> ConnReason.LAN_PIN_MISMATCH
                    "invalid_device_token" -> ConnReason.INVALID_DEVICE_TOKEN
                    else -> (failure as? LinkFailure)?.reason ?: ConnReason.CLOSED
                }
                if (activeSince != null || firstDisconnectReason == null) firstDisconnectReason = reason
                trace(reason)
                val fast = lan && activeSince != null && recovery != Recovery.STOP && code == null &&
                    discovery.network != null && fastRetry.allow(SystemClock.elapsedRealtime() - checkNotNull(activeSince))
                fallback = !fast && recovery == Recovery.FALLBACK
                if (fast) trace(ConnReason.FAST_RETRY)
                if (fallback) trace(ConnReason.FALLBACK)
                val retry = recovery != Recovery.STOP
                changeHostStatus(id) { it.copy(online = null, rttMs = null) }
                _state.value = _state.value.copy(
                    route = RouteState.DISCONNECTED,
                    phase = if (retry) ConnectionPhase.RECONNECTING else ConnectionPhase.ERROR,
                    rttMs = null,
                    reconnecting = retry,
                    error = when {
                        code == "invalid_device_token" -> "设备令牌已失效，请重新配对"
                        fallback || fast -> null
                        else -> failure.message ?: "主机连接失败"
                    },
                )
                if (!retry) {
                    trace(ConnReason.STOP)
                    break
                }
                if (fallback || fast) continue
                probes.waitToRetry(backoff)
                backoff = (backoff * 2).coerceAtMost(30_000)
                if (!reconnectEnabled()) {
                    _state.value = _state.value.copy(phase = ConnectionPhase.ERROR, reconnecting = false)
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
        activeLink?.close()
        activeLink = null
        _state.value = EndpointState()
        hostKey?.let { changeHostStatus(it) { status -> status.copy(online = null, rttMs = null) } }
    }

    private fun warnPin(id: String) = changeHostStatus(id) { it.copy(warning = PIN_WARNING) }

    private suspend fun rememberAuth(id: String, socket: HostLink, ok: AppFrame.Ok) {
        val address = socket.address
        val info = ok.hostInfo.copy(transport = socket.transport)
        persistHosts { hosts ->
            hosts.map { host ->
                if (host.key != id) host else host.syncRelay(ok.relayConfig, socket.trusted).copy(
                    hostInfo = info,
                    lastLanHost = address?.ip ?: host.lastLanHost,
                    lastLanPort = address?.port ?: host.lastLanPort,
                )
            }
        }
    }

    private suspend fun runConnection(
        id: String, deviceId: String, initial: HostLink, onSwitchToLan: () -> Unit, authenticated: () -> Unit,
    ) {
        var active = initial
        activeLink = initial
        try {
            coroutineScope {
                launch { readActive(id, deviceId, initial, false, authenticated) }
                if (initial.address != null || saved(id)?.lanCertFingerprint == null) return@coroutineScope
                _state.first { it.phase == ConnectionPhase.CONNECTED || it.phase == ConnectionPhase.HOST_OFFLINE }
                while (isActive) {
                    probes.awaitTrigger(discovery.network != null)
                    if (!canProbeLan(saved(id), discovery.network != null)) continue
                    if (_state.value.phase == ConnectionPhase.AUTHENTICATING) continue
                    val offline = _state.value.phase == ConnectionPhase.HOST_OFFLINE
                    _state.value = _state.value.copy(route = if (offline) RouteState.LAN_PROBING else RouteState.LAN_CANDIDATE)
                    var candidate: HostLink? = null
                    try {
                        val next = openLan(id)
                        candidate = next
                        if (offline && _state.value.phase == ConnectionPhase.HOST_OFFLINE) {
                            // 无活动流可接管，按首次连接处理，允许 hello 恢复完整快照。
                            initial.requests.beginDrain()
                            initial.close()
                            active = next
                            activeLink = next
                            onSwitchToLan()
                            readActive(id, deviceId, next, false, authenticated)
                            return@coroutineScope
                        }
                        // 认证恢复会先整体推进游标，再按序分发补发事件。等分发完毕才冻结候选游标。
                        val baseline = initial.replay.withLock { _state.value }
                        if (baseline.phase != ConnectionPhase.CONNECTED) continue
                        val before = baseline.sessionState
                        val host = checkNotNull(saved(id))
                        next.trace(ConnReason.AUTH_START)
                        next.send(AppFrame.Hello(deviceId, host.deviceToken, before.latestSeq, streamId = before.streamId))
                        val ok = withTimeoutOrNull(12_000) { next.payload() as? AppFrame.Ok }
                            ?: throw LinkFailure(ConnReason.AUTH_TIMEOUT, "等待局域网认证超时")
                        check(ok.hostInfo.hostId == id)
                        val catchUp = LanCatchUp(before.streamId, before.latestSeq, ok)
                        val promoted = catchUp.awaitPromotion({ _state.value }, next::payload)
                            ?: throw IOException("局域网事件未追平")
                        // 在主线程同一个非挂起区间转移读写权，旧连接只接收自己的 RPC 响应。
                        currentCoroutineContext().ensureActive()
                        if (initial.requests.snapshotSync.pending || _state.value.authentication != baseline.authentication) continue
                        val relayCursor = _state.value.sessionState.latestSeq
                        initial.requests.beginDrain()
                        active = next
                        activeLink = next
                        authentication = promoted.authentication
                        _state.value = promoted.copy(route = RouteState.RELAY_DRAINING)
                        onSwitchToLan()
                        authenticated()
                        publishHostState(id, promoted.sessionState)
                        launch {
                            try {
                                initial.requests.awaitDrain()
                            } finally {
                                initial.close()
                                if (activeLink === next) _state.value = _state.value.copy(route = RouteState.LAN_ACTIVE)
                            }
                        }
                        rememberAuth(id, next, ok)
                        ok.missedEvents.filter { it.seq > before.latestSeq && it.seq > relayCursor }.forEach {
                            _liveEvents.emit(HostEvent(id, it))
                        }
                        readActive(id, deviceId, next, true, authenticated)
                        return@coroutineScope
                    } catch (e: Exception) {
                        if (e is CancellationException || active !== initial) throw e
                        if (e is RemoteCallException) {
                            if (e.code in terminalErrors) throw e
                            if (e.code == "lan_pin_mismatch") warnPin(id)
                        }
                    } finally {
                        if (active === initial) {
                            candidate?.close()
                            if (activeLink === initial) _state.value = _state.value.copy(route = RouteState.RELAY_ACTIVE)
                        }
                    }
                }
            }
        } finally {
            if (activeLink === active) activeLink = null
            active.close()
        }
    }

    private fun recover(id: String, socket: HostLink, ok: AppFrame.Ok, since: Long): EndpointState {
        val previous = _state.value.sessionState
        val recovered = SessionReducer.authenticate(previous, ok, since)
        if (recovered.snapshotGeneration != previous.snapshotGeneration) sessionPageRequests.resetHost(id)
        return _state.value.copy(
            authentication = ++authentication,
            phase = ConnectionPhase.CONNECTED,
            reconnecting = false,
            route = if (socket.address != null) RouteState.LAN_ACTIVE else RouteState.RELAY_ACTIVE,
            hostInfo = ok.hostInfo.copy(transport = socket.transport),
            sessionState = recovered,
            error = null,
        )
    }

    private suspend fun readActive(
        id: String, deviceId: String, socket: HostLink, promoted: Boolean, authenticated: () -> Unit,
    ): Unit = coroutineScope {
        val heartbeat = launch {
            while (isActive && !socket.requests.draining) {
                socket.ping { rtt ->
                    launch update@{
                        if (activeLink !== socket) return@update
                        _state.value = _state.value.copy(rttMs = rtt)
                        changeHostStatus(id) { it.copy(rttMs = rtt, transport = socket.transport) }
                    }
                }
                delay(15_000)
                if (!socket.requests.draining && socket.pulse.idle()) {
                    throw LinkFailure(ConnReason.HEARTBEAT_IDLE_TIMEOUT, "主机心跳超时")
                }
            }
        }
        var since: Long? = null
        var timeout: Job? = null
        fun hello() {
            timeout?.cancel()
            val current = _state.value.sessionState
            since = current.latestSeq
            _state.value = _state.value.copy(phase = ConnectionPhase.AUTHENTICATING, error = null)
            socket.trace(ConnReason.AUTH_START)
            socket.send(AppFrame.Hello(deviceId, checkNotNull(saved(id)).deviceToken, current.latestSeq, streamId = current.streamId))
            timeout = launch { authDeadline() }
        }
        if (!promoted) {
            if (socket.address != null) hello()
            else timeout = launch {
                delay(12_000)
                throw LinkFailure(ConnReason.HANDSHAKE_TIMEOUT, "等待主机状态超时")
            }
        }
        while (true) {
            when (val frame = socket.requests.nextFrame(socket.frames.channel, socket.frames::unpack) ?: break) {
                is RelayFrame.HostStatus -> {
                    if (frame.hostId != id) continue
                    changeHostStatus(id) { it.copy(online = frame.online) }
                    if (!frame.online) {
                        if (socket.address != null) throw IOException("局域网主机离线")
                        timeout?.cancel()
                        since = null
                        socket.requests.snapshotSync.cancel()
                        socket.requests.fail("主机当前离线")
                        _state.value = _state.value.copy(phase = ConnectionPhase.HOST_OFFLINE, reconnecting = true, error = null)
                    } else if (since == null && _state.value.phase != ConnectionPhase.CONNECTED) hello()
                }
                is RelayFrame.Forward -> when (val payload = frame.payload) {
                    is AppFrame.Ok -> {
                        val cursor = since ?: continue
                        check(payload.hostInfo.hostId == id) { "认证响应与所选主机不一致" }
                        since = null
                        timeout?.cancel()
                        rememberAuth(id, socket, payload)
                        ensureActive()
                        val previous = _state.value.sessionState
                        val result = recover(id, socket, payload, cursor)
                        socket.replay.withLock {
                            _state.value = result
                            authenticated()
                            publishHostState(id, result.sessionState)
                            if (result.sessionState.snapshotGeneration == previous.snapshotGeneration &&
                                result.sessionState.latestSeq > cursor) {
                                for (event in payload.missedEvents) _liveEvents.emit(HostEvent(id, event))
                            }
                        }
                    }
                    is AppFrame.AuthError -> throw RemoteCallException(payload.code, payload.message)
                    is AppFrame.Event -> {
                        val current = _state.value.sessionState
                        if (_state.value.phase != ConnectionPhase.CONNECTED) continue
                        if (payload.isSnapshotInvalidated || payload.hasGapAfter(current.latestSeq)) {
                            if (payload.isSnapshotInvalidated && !current.snapshotInvalidated) {
                                _state.value = _state.value.copy(sessionState = current.copy(snapshotInvalidated = true))
                            }
                            socket.requests.snapshotSync.refresh(this, payload, socket::trace,
                                fetch = { method, requestId -> rpc(method, id, id = requestId) },
                                current = { _state.value.sessionState },
                            ) { refreshed ->
                                if (activeLink === socket) {
                                    sessionPageRequests.resetHost(id)
                                    _state.value = _state.value.copy(sessionState = refreshed)
                                    publishHostState(id, refreshed)
                                }
                            }
                            continue
                        }
                        if (!payload.acceptsAfter(current.latestSeq)) continue
                        val updated = SessionReducer.apply(current, payload)
                        _state.value = _state.value.copy(sessionState = updated)
                        if (current.runners != updated.runners || current.pendingCount != updated.pendingCount) {
                            publishHostState(id, updated)
                        }
                        _liveEvents.emit(HostEvent(id, payload))
                    }
                    else -> Unit
                }
                else -> Unit
            }
        }
        heartbeat.cancel()
        timeout?.cancel()
    }

    suspend fun refreshHostStatuses() = withContext(Dispatchers.Main.immediate) {
        if (!probeLock.tryLock()) return@withContext
        try {
            val ids = _hosts.value.map { it.key }
            val deviceId = withContext(Dispatchers.IO) { store.deviceId }
            for (id in ids) {
                if (watching(id)) continue
                var status = (_hostStatuses.value[id] ?: HostStatus()).copy(online = null, rttMs = null)
                if (canProbeLan(saved(id), discovery.network != null)) {
                    try {
                        status = probeHost(id, status, deviceId, openLan(id))
                    } catch (e: Exception) {
                        if (e is CancellationException) throw e
                        if (e is RemoteCallException && e.code == "lan_pin_mismatch") status = status.copy(warning = PIN_WARNING)
                    }
                }
                val host = saved(id) ?: continue
                if (status.online != true && host.relay != null && !watching(id)) {
                    status = probeHost(id, status, deviceId, openRelay(host.relay, id, host.access))
                }
                if (!watching(id) && saved(id) != null) changeHostStatus(id) { status }
            }
        } finally {
            probeLock.unlock()
        }
    }

    private fun watching(hostKey: String) = _state.value.hostKey == hostKey && connectionJob?.isActive == true

    private suspend fun probeHost(id: String, previous: HostStatus, deviceId: String, socket: HostLink): HostStatus {
        var status = previous.copy(online = null, rttMs = null, transport = socket.transport)
        var snapshotReceived = false
        var legacy = false
        try {
            val host = saved(id) ?: return status
            val pong = socket.pulse.probe(socket::send)
            if (socket.address != null) socket.send(AppFrame.Probe(deviceId, host.deviceToken))
            withTimeoutOrNull(4_000) {
                while (status.online == null || (status.online == true && !snapshotReceived)) {
                    when (val frame = socket.frames.receive()) {
                        is RelayFrame.HostStatus -> {
                            if (frame.hostId != host.hostId) continue
                            status = status.copy(online = frame.online)
                            if (frame.online && !snapshotReceived) {
                                socket.send(if (legacy) AppFrame.Hello(deviceId, host.deviceToken, 0) else AppFrame.Probe(deviceId, host.deviceToken))
                            }
                        }
                        is RelayFrame.Forward -> when (val payload = frame.payload) {
                            is AppFrame.ProbeOk -> if (payload.hostInfo.hostId == host.hostId) {
                                status = status.copy(
                                    online = true, warning = if (socket.address != null) null else status.warning,
                                    runnerIds = payload.runnerIds,
                                    pendingCount = payload.pendingCount,
                                    runningCount = payload.runningCount,
                                    sessionTotal = payload.sessionTotal,
                                )
                                snapshotReceived = true
                            }
                            is AppFrame.Ok -> if (payload.hostInfo.hostId == host.hostId) {
                                rememberAuth(id, socket, payload)
                                val summary = SessionReducer.replaceSnapshot(SessionState(), payload.snapshot, payload.latestSeq)
                                status = status.copy(
                                    online = true,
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
                            } else {
                                status = status.copy(online = false, warning = payload.message)
                                snapshotReceived = true
                            }
                            else -> Unit
                        }
                        else -> Unit
                    }
                }
                status = status.copy(rttMs = pong.await())
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            if (failure is RemoteCallException) status = status.copy(warning = failure.message)
        } finally {
            socket.close()
        }
        return status
    }

    private fun publishHostState(key: String, sessionState: SessionState) = changeHostStatus(key) {
        it.copy(
            online = true,
            transport = activeLink?.transport,
            rttMs = _state.value.rttMs,
            warning = if (activeLink?.address != null) null else it.warning?.takeIf { message -> message == PIN_WARNING },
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
            if (_hosts.value != updated) withContext(kotlinx.coroutines.NonCancellable) {
                withContext(Dispatchers.IO) { store.save(updated) }
                _hosts.value = updated
            }
        }
    }

    private fun openRelay(relay: String, hostId: String, access: String?): HostLink {
        val url = relay.replaceFirst(Regex("^ws"), "http").toHttpUrl().newBuilder()
            .encodedPath("/ws/client")
            .addQueryParameter("host_id", hostId)
            .build()
        val request = Request.Builder().url(url).apply {
            access?.let { header("Authorization", "Bearer $it") }
        }.build()
        return HostLink(client, request)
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

    fun clearCompletions(hostKey: String) {
        val current = _state.value
        if (current.hostKey == hostKey) _state.value = current.copy(sessionState = current.sessionState.clearCompletions())
    }

    override suspend fun createSession(
        workspaceId: String,
        runnerId: String,
        title: String,
        model: String?,
        thinkingLevel: String?,
        expectedHostKey: String?,
        permissionMode: PermissionMode?,
    ): Session = withContext(Dispatchers.Main.immediate) {
        val params = CreateSessionParams(workspaceId, runnerId, title, model, thinkingLevel, permissionMode)
        val result = rpc("core.create_session", expectedHostKey, WireJson.encodeToJsonElement(params).jsonObject)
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
        val auth = _state.value.authentication
        val data = rpc("plugins.list", host).jsonObject
        if (auth != _state.value.authentication) return
        val plugins = WireJson.decodeFromJsonElement<List<PluginSummary>>(data.arr("plugins"))
        val current = _state.value
        _state.value = current.copy(sessionState = current.sessionState.withPlugins(plugins))
    }

    internal suspend fun loadPluginViews(host: String?, slot: PluginSlot) {
        val auth = _state.value.authentication
        val initial = _state.value.sessionState
        val before = initial.pluginViews[slot]
        val result = rpc("plugins.get_views", host, buildJsonObject {
            put("plugin_id", slot.id)
            put("slots", JsonArray(listOf(JsonPrimitive(slot.slot))))
            put("ensure_started", true)
        }).jsonObject
        val state = _state.value.sessionState
        if (auth != _state.value.authentication || initial.pluginRun(slot.id) != state.pluginRun(slot.id)) return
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
        id: String = UUID.randomUUID().toString(),
    ): JsonElement = withContext(Dispatchers.Main.immediate) {
        val hostKey = requireConnected(expectedHostKey)
        val socket = checkNotNull(activeLink) { "主机连接已断开" }
        val request = AppFrame.RpcRequest(id, method, params)
        // 保持挂载和卸载的发出顺序，避免后台编码调度颠倒同一视口的操作。
        val frame = RelayFrame.Forward(request)
        val text = if (method == "plugins.set_slot_visible" || method == "plugins.webview_activate") {
            WireJson.encodeToString<RelayFrame>(frame)
        } else withContext(Dispatchers.Default) { WireJson.encodeToString<RelayFrame>(frame) }
        requireConnected(hostKey)
        check(activeLink === socket) { "连接已切换，请重试" }
        val response = socket.requests.register(id)
        try {
            socket.send(text)
            val result = withTimeoutOrNull(45_000) { response.await() }
                ?: throw IOException("主机响应超时")
            requireConnected(hostKey)
            result
        } finally {
            socket.requests.remove(id)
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
