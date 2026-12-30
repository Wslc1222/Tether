package xyz.tether.mobile

import android.os.SystemClock
import android.util.Log
import java.io.IOException
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.channels.ReceiveChannel
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.utf8Size

internal const val LAN_TRANSPORT = "局域网直连"
internal const val RELAY_TRANSPORT = "自建中继"
internal fun String.fitsFrame() = utf8Size() <= 8L * 1024 * 1024

enum class RouteState {
    DISCONNECTED, LAN_PROBING, LAN_ACTIVE, RELAY_CONNECTING, RELAY_ACTIVE, LAN_CANDIDATE, RELAY_DRAINING,
}

/** 一张请求表只由一个 WebSocket 持有，切换后即使 ID 重合也不会跨代交付。 */
internal class LinkRequests {
    val snapshotSync = SnapshotSync()
    private val pending = mutableMapOf<String, CompletableDeferred<JsonElement>>()
    private var drained: CompletableDeferred<Unit>? = null

    val draining get() = drained != null

    fun register(id: String): CompletableDeferred<JsonElement> {
        check(drained == null)
        return CompletableDeferred<JsonElement>().also { pending[id] = it }
    }

    fun remove(id: String): CompletableDeferred<JsonElement>? {
        val result = pending.remove(id)
        if (pending.isEmpty()) drained?.complete(Unit)
        return result
    }

    fun complete(response: AppFrame.RpcResponse) {
        val request = pending.remove(response.id) ?: return
        if (response.ok) request.complete(response.result ?: JsonNull)
        else request.completeExceptionally(RemoteCallException(
            response.error?.code ?: "remote_error", response.error?.message ?: "远程调用失败",
        ))
        if (pending.isEmpty()) drained?.complete(Unit)
    }

    fun fail(message: String) {
        val requests = pending.values.toList()
        pending.clear()
        requests.forEach { it.completeExceptionally(IOException(message)) }
        drained?.complete(Unit)
    }

    fun beginDrain() {
        drained = CompletableDeferred<Unit>().also { if (pending.isEmpty()) it.complete(Unit) }
    }

    suspend fun awaitDrain() {
        withTimeoutOrNull(45_000) { checkNotNull(drained).await() }
    }

    // 唯一读协程在恢复执行后再决定帧的归属。响应可能在切回前已出队、切回后才恢复。
    suspend fun <T> nextFrame(frames: ReceiveChannel<T>, unpack: (T) -> RelayFrame): RelayFrame? {
        while (true) {
            val received = frames.receiveCatching()
            currentCoroutineContext().ensureActive()
            val frame = received.getOrNull()?.let(unpack)
            if (frame == null) {
                if (!draining) throw received.exceptionOrNull() ?: IOException("主机连接已关闭")
                fail("中继连接已关闭")
                return null
            }
            val payload = (frame as? RelayFrame.Forward)?.payload
            if (payload is AppFrame.RpcResponse) {
                complete(payload)
                // 快照响应后的事件须等快照应用完毕再归约，避免覆盖较新的游标。
                snapshotSync.awaitApplied(payload.id)
            } else if (!draining) return frame
        }
    }
}

internal enum class Recovery { STOP, FALLBACK, RETRY }

internal val terminalErrors = setOf("invalid_device_token", "invalid_token", "unauthorized", "relay_access_denied")

internal fun recoveryAfter(code: String?, lan: Boolean, host: SavedHost?, autoReconnect: Boolean) = when {
    code in terminalErrors || host == null -> Recovery.STOP
    lan && host.relay != null -> Recovery.FALLBACK
    autoReconnect -> Recovery.RETRY
    else -> Recovery.STOP
}

internal fun canProbeLan(host: SavedHost?, wifi: Boolean) = wifi && host?.lanCertFingerprint != null

internal enum class ConnReason {
    OPEN, AUTH_START, CONNECTED, CLOSED, AUTH_TIMEOUT, HANDSHAKE_TIMEOUT, HEARTBEAT_IDLE_TIMEOUT,
    QUEUE_OVERFLOW, INVALID_FRAME, WIFI_LOST, LAN_CONNECT_TIMEOUT, LAN_PIN_MISMATCH,
    INVALID_DEVICE_TOKEN, SEQ_GAP, SNAPSHOT_INVALIDATED, SNAPSHOT_UNAVAILABLE, SNAPSHOT_FAILED, FAST_RETRY, FALLBACK, STOP,
}

internal class LinkFailure(val reason: ConnReason, message: String) : IOException(message)

internal suspend fun authDeadline(): Nothing {
    kotlinx.coroutines.delay(12_000)
    throw LinkFailure(ConnReason.AUTH_TIMEOUT, "等待主机认证超时")
}

/** 网络线程只更新存活时间并交付匹配的测速结果。 */
internal class LinkPulse(private val now: () -> Long = SystemClock::elapsedRealtime) {
    private data class Pending(val ts: Long, val startedAt: Long, val complete: (Long) -> Unit)
    private val pending = AtomicReference<Pending?>()
    @Volatile var lastInboundAt = now()
        private set

    fun opened() { lastInboundAt = now() }

    fun ping(send: (RelayFrame.Ping) -> Unit, complete: (Long) -> Unit) {
        val ping = Pending(System.currentTimeMillis(), now(), complete)
        pending.set(ping)
        send(RelayFrame.Ping(ping.ts))
    }

    fun probe(send: (RelayFrame.Ping) -> Unit): CompletableDeferred<Long> {
        val pong = CompletableDeferred<Long>()
        ping(send) { pong.complete(it) }
        return pong
    }

    fun inbound(frame: RelayFrame) {
        val received = now()
        lastInboundAt = received
        if (frame !is RelayFrame.Pong) return
        val ping = pending.get() ?: return
        if (frame.ts == ping.ts && pending.compareAndSet(ping, null)) ping.complete(received - ping.startedAt)
    }

    fun idle() = now() - lastInboundAt > 45_000L
}

internal class InboundQueue {
    data class Entry(val frame: RelayFrame, val bytes: Long)
    val channel = Channel<Entry>(128)
    private val bytes = AtomicLong()
    private val count = AtomicLong()
    val level get() = "frames=${count.get()} bytes=${bytes.get()}"

    fun offer(frame: RelayFrame, size: Long): Boolean {
        val entry = Entry(frame, size)
        count.incrementAndGet()
        if (bytes.addAndGet(size) <= 16L * 1024 * 1024 && channel.trySend(entry).isSuccess) return true
        unpack(entry)
        return false
    }

    fun unpack(entry: Entry): RelayFrame {
        count.decrementAndGet()
        bytes.addAndGet(-entry.bytes)
        return entry.frame
    }

    suspend fun receive() = unpack(channel.receive())
}

private val linkIds = AtomicLong()

internal class HostLink(
    client: OkHttpClient, request: Request,
    val address: LanAddress? = null,
    val tls: LanTls? = null,
) {
    val trusted = request.url.isHttps && (tls == null || tls.pinned)
    val requests = LinkRequests()
    val replay = Mutex()
    val transport = if (address != null) LAN_TRANSPORT else RELAY_TRANSPORT
    val frames = InboundQueue()
    val pulse = LinkPulse()
    val lastInboundAt get() = pulse.lastInboundAt
    private val generation = linkIds.incrementAndGet()
    private val startedAt = SystemClock.elapsedRealtime()

    fun trace(reason: ConnReason) {
        val route = if (address == null) "relay" else "lan"
        Log.i("TetherConn", "link=$generation route=$route reason=${reason.name.lowercase()} " +
            "elapsed_ms=${SystemClock.elapsedRealtime() - startedAt} idle_ms=${SystemClock.elapsedRealtime() - lastInboundAt} ${frames.level}")
    }

    private val socket = client.newWebSocket(request, object : WebSocketListener() {
        override fun onOpen(webSocket: WebSocket, response: Response) {
            pulse.opened()
            trace(ConnReason.OPEN)
        }

        override fun onMessage(webSocket: WebSocket, text: String) {
            val size = text.utf8Size()
            if (size > 8L * 1024 * 1024) {
                frames.channel.close(IOException("消息超过 8 MiB 上限"))
                webSocket.cancel()
                return
            }
            val frame = try {
                WireJson.decodeFromString<RelayFrame>(text)
            } catch (_: IllegalArgumentException) {
                trace(ConnReason.INVALID_FRAME)
                frames.channel.close(IOException("收到无法识别的协议帧"))
                webSocket.cancel()
                return
            }
            pulse.inbound(frame)
            if (frame is RelayFrame.Pong) return
            if (frame is RelayFrame.Ping) {
                webSocket.send(WireJson.encodeToString<RelayFrame>(RelayFrame.Pong(frame.ts, System.currentTimeMillis())))
            } else if (!frames.offer(frame, size)) {
                trace(ConnReason.QUEUE_OVERFLOW)
                frames.channel.close(LinkFailure(ConnReason.QUEUE_OVERFLOW, "实时事件积压，正在重新同步"))
                webSocket.cancel()
            }
        }

        override fun onMessage(webSocket: WebSocket, bytes: okio.ByteString) {
            frames.channel.close(IOException("主机发送了非文本协议帧"))
            webSocket.cancel()
        }

        override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
            webSocket.close(1000, null)
            frames.channel.close()
        }

        override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
            frames.channel.close()
        }

        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
            val exception = if (tls != null) {
                if (tls.mismatch) RemoteCallException("lan_pin_mismatch", PIN_WARNING)
                else IOException("局域网不可达")
            } else when (response?.code) {
                401, 403 -> RemoteCallException("relay_access_denied", "中继拒绝访问，请检查访问令牌")
                null -> when (t) {
                    is javax.net.ssl.SSLException -> IOException("中继 TLS 验证失败")
                    is java.net.UnknownHostException -> IOException("无法解析中继域名")
                    else -> IOException("无法连接中继")
                }
                else -> IOException("中继握手失败（HTTP ${response.code}）")
            }
            frames.channel.close(exception)
        }
    })

    fun send(text: String) {
        if (!text.fitsFrame()) throw IOException("消息超过 8 MiB 上限")
        if (!socket.send(text)) throw IOException("主机连接已关闭")
    }

    fun send(frame: RelayFrame) = send(WireJson.encodeToString<RelayFrame>(frame))
    fun send(payload: AppFrame) = send(RelayFrame.Forward(payload))

    fun ping(complete: (Long) -> Unit) = pulse.ping(::send, complete)

    suspend fun payload(): AppFrame {
        while (true) {
            when (val frame = frames.receive()) {
                is RelayFrame.HostStatus -> if (!frame.online) throw IOException("局域网主机已离线")
                is RelayFrame.Forward -> {
                    val payload = frame.payload
                    if (payload is AppFrame.AuthError) throw RemoteCallException(payload.code, payload.message)
                    return payload
                }
                else -> Unit
            }
        }
    }

    fun failLan() {
        trace(ConnReason.WIFI_LOST)
        frames.channel.close(LinkFailure(ConnReason.WIFI_LOST, "Wi-Fi 已断开"))
        socket.cancel()
    }

    fun close() {
        requests.fail("主机连接已断开")
        frames.channel.cancel()
        socket.cancel()
    }
}
