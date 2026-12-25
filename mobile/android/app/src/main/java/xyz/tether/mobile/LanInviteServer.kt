package xyz.tether.mobile

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import java.io.InputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.intOrNull

internal fun phoneTxtName(name: String): String {
    val bytes = name.encodeToByteArray()
    if (bytes.size <= 64) return name
    var end = 64
    // 若第一个被舍弃的字节是续字节，退回该码点的起始位置。
    while (bytes[end].toInt() and 0xc0 == 0x80) end--
    return bytes.decodeToString(endIndex = end)
}

internal fun readLanInvite(input: InputStream, peer: InetAddress): LanMac {
    val header = StringBuilder()
    while (!header.endsWith("\r\n\r\n")) {
        val byte = input.read()
        require(byte in 0..127 && header.length < 8192)
        header.append(byte.toChar())
    }
    val lines = header.split("\r\n")
    require(lines.first() in listOf("POST /tether/lan-invite HTTP/1.1", "POST /tether/lan-invite HTTP/1.0"))
    val fields = lines.drop(1).filter { it.isNotEmpty() }.groupBy { it.substringBefore(':').trim().lowercase() }
    require("transfer-encoding" !in fields)
    val length = fields["content-length"]?.singleOrNull()?.substringAfter(':')?.trim()?.toIntOrNull()
    require(length != null && length in 1..8192)
    val bytes = ByteArray(length)
    var offset = 0
    while (offset < length) {
        val count = input.read(bytes, offset, length - offset)
        require(count > 0)
        offset += count
    }
    val body = WireJson.decodeFromString<JsonObject>(bytes.decodeToString(throwOnInvalidSequence = true))
    fun field(key: String) = (body.getValue(key) as JsonPrimitive).also { require(it.isString) }.content
    val id = field("host_id")
    val prefix = field("cert_fp_prefix")
    val port = (body["lan_port"] as? JsonPrimitive)?.takeUnless { it.isString }?.intOrNull
    require(body["v"] == JsonPrimitive(1) && port != null && port in 1..65535)
    require(id.matches(Regex("[A-Za-z0-9_-]{6,64}")) && prefix.matches(fingerprintPrefix))
    val name = field("host_name")
    require(name.isNotBlank())
    val ip = requireNotNull(lanAddress(listOf(peer))?.hostAddress)
    return LanMac(HostInfo(id, name, field("os_version"), field("tether_version")), LanAddress(ip, port), prefix)
}

/** 由主机页的 RESUMED 作用域持有。只投递邀请，用户确认前不发起连接。 */
internal suspend fun listenForInvites(
    context: Context, deviceId: String, name: String, offer: (LanMac) -> Boolean,
): Unit = coroutineScope {
    val nsd = context.getSystemService(NsdManager::class.java) ?: return@coroutineScope
    maintainNsd { failed ->
        val server = ServerSocket(0)
        val current = AtomicReference<Socket>()
        val registration = object : NsdManager.RegistrationListener {
            override fun onRegistrationFailed(info: NsdServiceInfo, code: Int) = failed()
            override fun onServiceRegistered(info: NsdServiceInfo) = Unit
            override fun onServiceUnregistered(info: NsdServiceInfo) = failed()
            override fun onUnregistrationFailed(info: NsdServiceInfo, code: Int) = Unit
        }
        runCatching {
            nsd.registerService(NsdServiceInfo().apply {
                serviceType = "_tether-phone._tcp"
                serviceName = "Tether-${deviceId.take(8)}"
                port = server.localPort
                setAttribute("v", "1")
                setAttribute("device_id", deviceId)
                setAttribute("name", phoneTxtName(name))
            }, NsdManager.PROTOCOL_DNS_SD, registration)
        }.onFailure { failed() }
        val worker = launch(Dispatchers.IO) {
            var nextAllowed: Long? = null
            while (isActive && !server.isClosed) {
                val client = runCatching { server.accept() }.getOrNull() ?: break
                client.use {
                    current.set(client)
                    if (!isActive) return@launch
                    client.soTimeout = 3000
                    val request = runCatching { readLanInvite(client.getInputStream().buffered(), client.inetAddress) }.getOrNull()
                    val now = System.nanoTime()
                    val status = when {
                        request == null -> "400 Bad Request"
                        nextAllowed?.let { now < it } == true -> "429 Too Many Requests"
                        else -> {
                            nextAllowed = now + 5_000_000_000L
                            if (withContext(Dispatchers.Main.immediate) { offer(request) }) "202 Accepted"
                            else "409 Conflict"
                        }
                    }
                    val body = if (status == "202 Accepted") """{"ok":true}""" else """{"ok":false}"""
                    val response = "HTTP/1.1 $status\r\nContent-Type: application/json\r\n" +
                        "Content-Length: ${body.length}\r\nConnection: close\r\n\r\n$body"
                    runCatching { client.getOutputStream().write(response.encodeToByteArray()) }
                }
                current.set(null)
            }
        }
        worker.invokeOnCompletion { failed() }
        AutoCloseable {
            worker.cancel()
            server.close()
            current.get()?.close()
            runCatching { nsd.unregisterService(registration) }
        }
    }
}
