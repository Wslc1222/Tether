package xyz.tether.mobile

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okio.ByteString.Companion.toByteString
import java.io.InputStream
import java.io.OutputStream
import java.net.URI
import java.security.MessageDigest
import java.util.concurrent.TimeUnit

internal const val DEFAULT_UPDATE_URL = "https://updates.example.com/apps/tether-android/update.json"
private const val MAX_MANIFEST = 128L * 1024
private const val MAX_APK = 256L * 1024 * 1024
private val digestPattern = Regex("[a-fA-F0-9]{64}")

internal data class UpdateManifest(
    val versionCode: Int,
    val versionName: String,
    val downloadUrl: HttpUrl,
    val fileSize: Long,
    val sha256: String,
    val notes: String,
    val minSdk: Int?,
    val signerSha256: Set<String>?,
) {
    val newer get() = versionCode > BuildConfig.VERSION_CODE
}

internal fun updateUrl(value: String, allowLocalHttp: Boolean): HttpUrl {
    val uri = URI(value)
    require(uri.host != null && uri.rawUserInfo == null && uri.rawFragment == null)
    val url = value.toHttpUrl()
    require(url.isHttps || (allowLocalHttp && uri.host.lowercase() in setOf("localhost", "127.0.0.1", "[::1]")))
    return url
}

internal fun parseUpdate(json: String, source: HttpUrl): UpdateManifest {
    val fields = Json.parseToJsonElement(json).jsonObject
    fun string(key: String) = fields[key]?.jsonPrimitive?.let {
        require(it.isString)
        it.content
    }
    fun number(key: String) = fields[key]?.jsonPrimitive?.let {
        require(!it.isString && it.content.matches(Regex("[1-9][0-9]*")))
        it.content.toInt()
    }
    require(number("schemaVersion") == 1)
    require(string("applicationId") == BuildConfig.APPLICATION_ID && string("platform") == "android")
    val version = requireNotNull(string("versionName"))
    require(version.isNotBlank() && version.length <= 80 && version.none { it in "/\\\r\n" })
    val apkUrl = string("apkUrl")
    val url = requireNotNull(string("downloadUrl") ?: apkUrl)
    require(apkUrl == null || apkUrl == url)
    val size = requireNotNull(number("fileSize")).toLong()
    require(size <= MAX_APK)
    val hash = requireNotNull(string("sha256"))
    require(digestPattern.matches(hash))
    val notes = string("notes").orEmpty()
    require(notes.length <= 8000)
    val signers = fields["signerSha256"]?.jsonArray?.let { values ->
        require(values.size in 1..8)
        val unique = values.map { item ->
            require(item is JsonPrimitive && item.isString && digestPattern.matches(item.content))
            item.content.lowercase()
        }.toSet()
        require(unique.size == values.size)
        unique
    }
    return UpdateManifest(requireNotNull(number("versionCode")), version,
        updateUrl(url, allowLocalHttp = !source.isHttps), size, hash.lowercase(), notes, number("minSdk"), signers)
}

// 更新请求独立于主机连接，不继承业务拦截器或凭据。
private val manifestClient = OkHttpClient.Builder()
    .followRedirects(false).followSslRedirects(false)
    .connectTimeout(15, TimeUnit.SECONDS).readTimeout(20, TimeUnit.SECONDS).build()
private val apkClient = manifestClient.newBuilder().readTimeout(30, TimeUnit.SECONDS).build()

internal fun updateCall(url: HttpUrl, download: Boolean = false) =
    (if (download) apkClient else manifestClient).newCall(Request.Builder().url(url)
        .header("User-Agent", "Tether-Android/${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})")
        .build())

internal fun Response.readUpdate(): UpdateManifest {
    require(code == 200)
    val body = requireNotNull(body)
    require(body.contentLength() <= MAX_MANIFEST)
    val stream = body.source()
    require(!stream.request(MAX_MANIFEST + 1))
    return parseUpdate(stream.readByteArray().decodeToString(throwOnInvalidSequence = true), request.url)
}

internal fun UpdateManifest.verifyStream(input: InputStream, output: OutputStream? = null, progress: (Int) -> Unit = {}) {
    val sha = MessageDigest.getInstance("SHA-256")
    val buffer = ByteArray(64 * 1024)
    var bytes = 0L
    var percent = 0
    while (true) {
        val count = input.read(buffer, 0, minOf(buffer.size.toLong(), fileSize - bytes + 1).toInt())
        if (count < 0) break
        bytes += count
        require(bytes <= fileSize)
        sha.update(buffer, 0, count)
        output?.write(buffer, 0, count)
        val next = (bytes * 100 / fileSize).toInt()
        if (next != percent) {
            percent = next
            progress(percent)
        }
    }
    require(bytes == fileSize && sha.digest().toByteString().hex() == sha256)
}
