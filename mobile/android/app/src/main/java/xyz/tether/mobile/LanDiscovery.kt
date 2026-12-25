package xyz.tether.mobile

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import androidx.annotation.RequiresApi
import java.net.Inet4Address
import java.net.InetAddress
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

internal data class LanAddress(val ip: String, val port: Int)
internal data class LanMac(val info: HostInfo, val address: LanAddress, val prefix: String)

internal fun lanAddress(addresses: List<InetAddress>): InetAddress? =
    addresses.filterNot {
        it.isAnyLocalAddress || it.isLoopbackAddress || it.isMulticastAddress || it.isLinkLocalAddress
    }.minByOrNull { when {
        it is Inet4Address && it.isSiteLocalAddress -> 0
        it is Inet4Address -> 1
        else -> 2
    } }

internal enum class ProbeTrigger { NETWORK, SERVICE, FOREGROUND, TIMER }

/** 每次注册独享失败信号。释放本轮资源后才重试，退出前台取消等待与重试。 */
internal suspend fun maintainNsd(start: (failed: () -> Unit) -> AutoCloseable) {
    while (true) {
        val failed = CompletableDeferred<Unit>()
        val subscription = start { failed.complete(Unit) }
        try {
            failed.await()
        } finally {
            subscription.close()
        }
        delay(5_000)
    }
}

@Suppress("DEPRECATION")
internal class LanDiscovery(
    context: Context,
    private val scope: CoroutineScope,
    private val trigger: (ProbeTrigger, String?) -> Unit,
) {
    private val main = Handler(Looper.getMainLooper())
    private val nsd = context.getSystemService(NsdManager::class.java)
    private val wifi = context.getSystemService(WifiManager::class.java)
    private val services = mutableMapOf<String, LanMac>()
    private val _nearby = MutableStateFlow<Map<String, LanMac>>(emptyMap())
    val nearby = _nearby.asStateFlow()
    private var discoveryJob: Job? = null
    private var browse: Browse? = null
    private val networks = linkedMapOf<Network, NetworkCapabilities>()
    val network: Network? get() = networks.keys.lastOrNull()

    init {
        // 跟随 Application 生命周期，包含蜂窝为默认路由时仍可用的本地 Wi-Fi。
        val manager = context.getSystemService(ConnectivityManager::class.java)
        val request = NetworkRequest.Builder().addTransportType(NetworkCapabilities.TRANSPORT_WIFI).build()
        manager?.activeNetwork?.let { active ->
            manager.getNetworkCapabilities(active)?.takeIf { it.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) }
                ?.let { networks[active] = it }
        }
        manager?.registerNetworkCallback(request, object : ConnectivityManager.NetworkCallback() {
            override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
                if (networks.put(network, capabilities) != capabilities) trigger(ProbeTrigger.NETWORK, null)
            }
            override fun onLost(network: Network) {
                networks.remove(network)
                if (networks.isEmpty()) {
                    services.clear()
                    _nearby.value = emptyMap()
                }
                trigger(ProbeTrigger.NETWORK, null)
            }
        }, main)
    }

    fun foreground(visible: Boolean) {
        if (!visible) {
            discoveryJob?.cancel()
            discoveryJob = null
            return
        }
        if (discoveryJob == null && nsd != null) {
            discoveryJob = scope.launch {
                maintainNsd { failed ->
                    val listener = Browse(failed)
                    browse = listener
                    runCatching {
                        listener.lock?.acquire()
                        nsd.discoverServices("_tether-mobile._tcp", NsdManager.PROTOCOL_DNS_SD, listener)
                    }.onFailure { failed() }
                    AutoCloseable { listener.stop() }
                }
            }
        }
        trigger(ProbeTrigger.FOREGROUND, null)
    }

    private inner class Browse(val failed: () -> Unit) : NsdManager.DiscoveryListener {
        val lock = wifi?.createMulticastLock("tether-mobile")
        val found = mutableMapOf<String, NsdServiceInfo>()
        val pending = ArrayDeque<NsdServiceInfo>()
        var resolving = false
        val watches = mutableMapOf<String, Job>()

        fun stop() {
            if (browse !== this) return
            browse = null
            runCatching { nsd?.stopServiceDiscovery(this) }
            watches.values.forEach { it.cancel() }
            if (lock?.isHeld == true) lock.release()
            services.clear()
            _nearby.value = emptyMap()
        }

        override fun onDiscoveryStarted(type: String) = Unit
        override fun onDiscoveryStopped(type: String) { failed() }
        override fun onStartDiscoveryFailed(type: String, error: Int) { failed() }
        override fun onStopDiscoveryFailed(type: String, error: Int) { failed() }

        override fun onServiceFound(info: NsdServiceInfo) {
            main.post {
                if (browse !== this) return@post
                if (Build.VERSION.SDK_INT >= 34) {
                    if (found.putIfAbsent(info.serviceName, info) == null) watch(info)
                } else {
                    found[info.serviceName] = info
                    pending.add(info)
                    resolveNext()
                }
            }
        }

        override fun onServiceLost(info: NsdServiceInfo) {
            main.post {
                if (browse !== this) return@post
                val name = info.serviceName
                found.remove(name)
                watches.remove(name)?.cancel()
                update(name, null)
            }
        }

        private fun resolveNext() {
            if (browse !== this || resolving) return
            val next = pending.removeFirstOrNull() ?: return
            resolving = true
            val listener = object : NsdManager.ResolveListener {
                override fun onResolveFailed(info: NsdServiceInfo, code: Int) = done(null)
                override fun onServiceResolved(info: NsdServiceInfo) = done(info)
                fun done(result: NsdServiceInfo?) {
                    main.post {
                        if (browse !== this@Browse) return@post
                        if (found[next.serviceName] === next) {
                            update(next.serviceName, result)
                            if (result == null) main.postDelayed({
                                if (browse === this@Browse && found[next.serviceName] === next) {
                                    pending.add(next)
                                    resolveNext()
                                }
                            }, 5_000)
                        }
                        resolving = false
                        resolveNext()
                    }
                }
            }
            runCatching { nsd!!.resolveService(next, listener) }.onFailure { listener.done(null) }
        }

        @RequiresApi(34)
        private fun watch(info: NsdServiceInfo) {
            val name = info.serviceName
            watches[name] = scope.launch {
                maintainNsd { retry ->
                    val listener = object : NsdManager.ServiceInfoCallback {
                        override fun onServiceInfoCallbackRegistrationFailed(code: Int) = retry()
                        override fun onServiceInfoCallbackUnregistered() = retry()
                        override fun onServiceLost() { if (found[name] === info) update(name, null) }
                        override fun onServiceUpdated(updated: NsdServiceInfo) {
                            if (found[name] === info) update(name, updated)
                        }
                    }
                    runCatching {
                        nsd!!.registerServiceInfoCallback(info, { main.post(it) }, listener)
                    }.onFailure { retry() }
                    AutoCloseable {
                        runCatching { nsd?.unregisterServiceInfoCallback(listener) }
                        if (found[name] === info) update(name, null)
                    }
                }
            }
        }

        private fun update(name: String, info: NsdServiceInfo?) {
            if (browse !== this) return
            services.remove(name)
            if (info != null) {
                val txt = info.attributes.mapValues { it.value?.decodeToString().orEmpty() }
                val id = txt["host_id"].orEmpty()
                val prefix = txt["fp"].orEmpty()
                val ips = if (Build.VERSION.SDK_INT >= 34) info.hostAddresses else listOfNotNull(info.host)
                val ip = lanAddress(ips)?.hostAddress
                if (ip != null && info.port in 1..65535 && txt["v"] == "1" &&
                    id.matches(Regex("[A-Za-z0-9_-]{6,64}")) && prefix.matches(fingerprintPrefix)) {
                    services[name] = LanMac(HostInfo(id, txt["name"].orEmpty().ifBlank { name }),
                        LanAddress(ip, info.port), prefix)
                }
            }
            val old = _nearby.value
            val current = services.values.associateBy { it.info.hostId }
            _nearby.value = current
            for ((id, mac) in current) if (mac != old[id]) trigger(ProbeTrigger.SERVICE, id)
        }
    }
}

/** 只有当前主机的中继读循环消费。探测期间多个网络变动合并为一次后续探测。 */
internal class LanProbes {
    private val wake = Channel<ProbeTrigger>(Channel.CONFLATED)
    private var interval = 15_000L

    fun signal(source: ProbeTrigger, id: String?, active: String?) {
        if (id == null || id == active) wake.trySend(source)
    }

    fun reset() {
        wake.tryReceive()
        interval = 15_000L
    }

    suspend fun waitToRetry(backoff: Long) {
        withTimeoutOrNull(backoff) { wake.receive() }
    }

    suspend fun awaitTrigger(wifi: Boolean): ProbeTrigger {
        val reason = if (!wifi) wake.receive()
            else withTimeoutOrNull(interval) { wake.receive() } ?: ProbeTrigger.TIMER
        interval = if (reason == ProbeTrigger.TIMER) (interval * 2).coerceAtMost(300_000L) else 15_000L
        return reason
    }
}
