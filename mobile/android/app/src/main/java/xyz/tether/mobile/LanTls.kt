package xyz.tether.mobile

import java.net.Proxy
import java.nio.ByteBuffer
import java.security.MessageDigest
import java.security.SecureRandom
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.util.concurrent.TimeUnit
import javax.net.SocketFactory
import javax.net.ssl.SSLContext
import javax.net.ssl.X509TrustManager
import okhttp3.OkHttpClient
import okio.ByteString.Companion.toByteString

internal const val LAN_CONNECT_MS = 2_500L
internal val fingerprintPrefix = Regex("[a-f0-9]{16}")
internal const val PIN_WARNING = "局域网证书指纹不匹配，已阻止直连。请在 Mac 上核实主机身份。"

internal fun AppFrame.Paired.verifyLanPairing(expectedDevice: String, expectedHost: String, tlsFingerprint: String) {
    check(deviceId == expectedDevice && hostInfo.hostId == expectedHost && deviceToken.isNotBlank()) {
        "配对响应与所选设备不一致"
    }
    check(certFingerprint == tlsFingerprint) { PIN_WARNING }
}

internal fun lanNonce() = ByteArray(16).also { SecureRandom().nextBytes(it) }.toByteString().hex()

internal fun lanSas(fingerprint: String, hostId: String, deviceId: String, nonce: String): String {
    val input = "tether-lan-pair-v1\n$fingerprint\n$hostId\n$deviceId\n$nonce"
    val digest = MessageDigest.getInstance("SHA-256").digest(input.encodeToByteArray())
    val code = (ByteBuffer.wrap(digest).int.toUInt() % 1_000_000u).toString().padStart(6, '0')
    return code.take(3) + "-" + code.takeLast(3)
}

/** 每次拨号独立使用。仅未配对请求可以用发现前缀，已配对请求必须完整匹配。 */
internal class LanTls(private val pin: String?, private val prefix: String? = null) : X509TrustManager {
    init {
        require(pin != null || prefix != null)
        require(prefix == null || prefix.matches(fingerprintPrefix))
    }

    val pinned get() = pin != null

    @Volatile var mismatch = false
        private set
    @Volatile var fingerprint: String? = null
        private set

    internal fun verifyDer(der: ByteArray): Boolean {
        val actual = der.toByteString().sha256().hex()
        if ((pin != null && pin != actual) || (prefix != null && !actual.startsWith(prefix))) {
            mismatch = true
            return false
        }
        fingerprint = actual
        return true
    }

    override fun checkServerTrusted(chain: Array<out X509Certificate>, authType: String) {
        if (chain.isEmpty() || !verifyDer(chain.first().encoded)) throw CertificateException(PIN_WARNING)
    }

    override fun checkClientTrusted(chain: Array<out X509Certificate>, authType: String): Nothing =
        throw CertificateException("不支持客户端证书")

    override fun getAcceptedIssuers() = emptyArray<X509Certificate>()

    fun client(network: SocketFactory?): OkHttpClient {
        val context = SSLContext.getInstance("TLS").apply { init(null, arrayOf(this@LanTls), null) }
        return OkHttpClient.Builder()
            .proxy(Proxy.NO_PROXY)
            .apply { network?.let { socketFactory(it) } }
            .connectTimeout(LAN_CONNECT_MS, TimeUnit.MILLISECONDS)
            .readTimeout(0, TimeUnit.MILLISECONDS)
            .followRedirects(false)
            .sslSocketFactory(context.socketFactory, this)
            .hostnameVerifier { _, session -> verifyDer(session.peerCertificates.first().encoded) }
            .build()
    }
}
