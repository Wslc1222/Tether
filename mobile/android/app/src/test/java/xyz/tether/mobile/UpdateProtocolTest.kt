package xyz.tether.mobile

import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import okhttp3.HttpUrl.Companion.toHttpUrl
import okio.ByteString.Companion.encodeUtf8
import org.junit.After
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

@OptIn(ExperimentalCoroutinesApi::class)
class UpdateProtocolTest {
    @get:Rule val temp = TemporaryFolder()
    private val source = "https://updates.example.com/apps/tether-android/update.json".toHttpUrl()
    private val hash = "abc".encodeUtf8().sha256().hex()
    private val manifest = """{"schemaVersion":1,"applicationId":"xyz.tether.mobile","platform":"android",
        "versionCode":3,"versionName":"1","downloadUrl":"https://host/app.apk","fileSize":3,"sha256":"$hash"}"""
    private val server = MockWebServer()
    private val root = server.url("/").toString().removeSuffix("/")
    private val localManifest = manifest.replace("https://host", root)

    @After fun close() = server.shutdown()

    @Test fun missingSourceSkipsStartupAndExplainsManualCheck() = runTest {
        val updater = AppUpdater(this, temp.root, null, { _, _ -> }, { false },
            StandardTestDispatcher(testScheduler), defaultUrl = null)
        updater.startup(true)
        runCurrent()
        assertSame(UpdateState.Idle, updater.state.value)
        updater.check()
        runCurrent()
        assertEquals("未配置更新源，请先设置自定义更新源", (updater.state.value as UpdateState.Failed).message)
    }

    @Test fun identityTypesAndBounds() {
        for ((key, bad) in listOf(
            "schemaVersion" to "2", "applicationId" to "\"other\"", "platform" to "\"linux\"",
            "versionCode" to "0", "versionCode" to "2147483648", "versionCode" to "3.1", "versionCode" to "\"3\"",
            "versionName" to "\"\"", "versionName" to "\"a/b\"", "versionName" to "\"a\\nb\"",
            "versionName" to "\"${"a".repeat(81)}\"", "fileSize" to "268435457", "fileSize" to "-1",
            "sha256" to "\"${"z".repeat(64)}\"",
        )) {
            val json = manifest.replace(Regex("\"$key\":[^,}]+")) { "\"$key\":$bad" }
            assertThrows(key, IllegalArgumentException::class.java) { parseUpdate(json, source) }
        }
        for (extra in listOf(
            """"minSdk":0""", """"notes":"${"a".repeat(8001)}"""", """"notes":null""",
            """"apkUrl":"https://host/other"""", """"signerSha256":[]""", """"signerSha256":["bad"]""",
            """"signerSha256":["$hash","${hash.uppercase()}"]"""",
            """"signerSha256":[${(0..8).joinToString { "\"${it.toString().repeat(64)}\"" }}]""",
        )) {
            assertThrows(IllegalArgumentException::class.java) { parseUpdate(manifest.dropLast(1) + ",$extra}", source) }
        }
        val max = manifest.replace("downloadUrl", "apkUrl").replace("Code\":3", "Code\":2147483647")
        assertTrue(parseUpdate(max, source).newer)
        for (code in 1..2) assertFalse(parseUpdate(manifest.replace("Code\":3", "Code\":$code"), source).newer)
    }

    @Test fun cleartextRequiresExplicitLoopbackOnBothEnds() {
        for (url in listOf("http://example.org", "http://127.0.0.2", "http://localhost.example",
            "https://name@host/app", "https://@host", "https://host/#fragment", "ftp://host/app")) {
            assertTrue(runCatching { updateUrl(url, true) }.isFailure)
            assertTrue(runCatching { parseUpdate(manifest.replace("https://host/app.apk", url), root.toHttpUrl()) }.isFailure)
        }
        for (host in listOf("localhost", "127.0.0.1", "[::1]")) {
            val local = "http://$host:8000"
            assertThrows(IllegalArgumentException::class.java) { updateUrl(local, false) }
            assertThrows(IllegalArgumentException::class.java) { parseUpdate(localManifest, source) }
            assertTrue(parseUpdate(localManifest, updateUrl(local, true)).newer)
        }
    }

    @Test fun signingAndVersionAcrossSdkLevels() {
        val update = parseUpdate(manifest, source)
        for (sdk in listOf(26, 27, 28, 36)) {
            val signers = currentSigners(sdk, false, if (sdk >= 28) listOf("old", hash) else listOf(hash))
            assertEquals(setOf(hash), signers)
            val apk = UpdatePackage(BuildConfig.APPLICATION_ID, 3L, 26, signers)
            update.verifyPackage(apk, signers, sdk)
            val both = currentSigners(sdk, sdk >= 28, listOf("other", hash))
            assertEquals(2, both.size)
            update.verifyPackage(apk.copy(signers = both), both, sdk)
            for (bad in listOf(apk.copy(name = "other"), apk.copy(versionCode = 2),
                apk.copy(versionCode = 0x100000003), apk.copy(minSdk = sdk + 1), apk.copy(signers = both))) {
                assertThrows(IllegalArgumentException::class.java) { update.verifyPackage(bad, signers, sdk) }
            }
            assertThrows(IllegalArgumentException::class.java) {
                update.copy(signerSha256 = signers).verifyPackage(apk.copy(signers = both), both, sdk)
            }
            assertThrows(IllegalArgumentException::class.java) {
                update.verifyPackage(apk.copy(signers = emptySet()), emptySet(), sdk)
            }
            assertThrows(IllegalArgumentException::class.java) {
                update.copy(minSdk = sdk + 1).verifyPackage(apk, signers, sdk)
            }
        }
    }

    @Test fun manifestLimitsHeadersAndRedirects() {
        server.enqueue(MockResponse().setChunkedBody(manifest.padEnd(128 * 1024), 512))
        server.enqueue(MockResponse().setChunkedBody(manifest.padEnd(128 * 1024 + 1), 512))
        server.enqueue(MockResponse().setResponseCode(302).addHeader("Location", "$root/ok"))
        server.enqueue(MockResponse().setBody(manifest))
        fun fetch(path: String) = updateCall("$root/$path".toHttpUrl()).execute().use { it.readUpdate() }
        assertTrue(fetch("ok").newer)
        val headers = server.takeRequest().headers
        assertEquals("Tether-Android/${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})", headers["User-Agent"])
        assertNull(headers["Cookie"])
        assertNull(headers["Authorization"])
        assertThrows(IllegalArgumentException::class.java) { fetch("big") }
        assertThrows(IllegalArgumentException::class.java) { fetch("redirect") }
    }

    @Test fun cancellationSourceChangeRetryAndPermissionReturn() = runTest {
        var permission = false
        server.enqueue(MockResponse().setBody(localManifest))
        server.enqueue(MockResponse().setBody(localManifest))
        val updater = AppUpdater(this, temp.root, root, { _, _ -> }, { permission }, StandardTestDispatcher(testScheduler))
        updater.startup(true)
        runCurrent()
        updater.changeSource("$root/new")
        assertSame(UpdateState.Idle, updater.state.value)
        updater.check()
        runCurrent()
        updater.download()
        updater.check()
        assertTrue(updater.state.value is UpdateState.Downloading)
        updater.cancel()
        runCurrent()
        assertTrue(updater.state.value is UpdateState.Available)
        for (bad in listOf("abcd", "ab", "xyz")) {
            server.enqueue(MockResponse().setChunkedBody(bad, 1))
            updater.download()
            runCurrent()
            assertNotNull((updater.state.value as UpdateState.Available).error)
            assertTrue(temp.root.listFiles()!!.isEmpty())
        }
        repeat(2) { server.enqueue(MockResponse().setBody("abc")) }
        updater.download()
        runCurrent()
        val ready = updater.state.value as UpdateState.Ready
        assertFalse(ready.permitted)
        updater.install(ready) {}
        permission = true
        updater.resume()
        runCurrent()
        val allowed = updater.state.value as UpdateState.Ready
        assertTrue(allowed.permitted)
        assertFalse(allowed.launch)
        updater.install(allowed) {}
        updater.resume()
        runCurrent()
        assertTrue((updater.state.value as UpdateState.Ready).opened)
        ready.file.writeText("xyz")
        updater.resume()
        runCurrent()
        assertFalse(ready.file.exists())
        updater.download()
        runCurrent()
        val stale = updater.state.value as UpdateState.Ready
        updater.changeSource(null)
        updater.install(stale) { fail("换源后仍能打开旧安装包") }
        assertFalse(stale.file.exists())
        assertSame(UpdateState.Idle, updater.state.value)
    }

    @Test fun staleDownloadCompletionCannotRestoreReady() = runTest {
        server.enqueue(MockResponse().setBody(localManifest))
        server.enqueue(MockResponse().setBody("abc"))
        lateinit var updater: AppUpdater
        updater = AppUpdater(this, temp.root, root, { _, _ ->
            // 测试调度器让换源发生在 IO 核验结束、主线程发布 Ready 之前。
            updater.changeSource(null)
        }, { true }, StandardTestDispatcher(testScheduler))
        updater.check()
        runCurrent()
        updater.download()
        runCurrent()
        assertSame(UpdateState.Idle, updater.state.value)
        assertTrue(temp.root.listFiles()!!.isEmpty())
    }
}
