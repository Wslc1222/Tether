package xyz.tether.mobile

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import okhttp3.Call
import java.io.File

internal sealed class UpdateState(val manifest: UpdateManifest? = null) {
    data object Idle : UpdateState()
    data object Checking : UpdateState()
    data object Current : UpdateState()
    class Failed(val message: String) : UpdateState()
    class Available(val update: UpdateManifest, val error: String? = null) : UpdateState(update)
    class Downloading(val update: UpdateManifest, val percent: Int) : UpdateState(update)
    class Verifying(update: UpdateManifest) : UpdateState(update)
    class Ready(
        val update: UpdateManifest,
        val file: File,
        val permitted: Boolean,
        val launch: Boolean,
        val opened: Boolean = false,
    ) : UpdateState(update)
}

// 入口及状态变更都在 AppContainer 的主线程作用域，网络和 APK 核验在 IO 线程。
internal class AppUpdater(
    private val scope: CoroutineScope,
    private val directory: File,
    private var customUrl: String?,
    private val verify: (File, UpdateManifest) -> Unit,
    private val canInstall: () -> Boolean,
    private val io: CoroutineDispatcher = Dispatchers.IO,
    private val defaultUrl: String? = DEFAULT_UPDATE_URL,
) {
    private val mutableState = MutableStateFlow<UpdateState>(UpdateState.Idle)
    val state = mutableState.asStateFlow()
    private val cleanup = scope.async(io) {
        directory.listFiles()?.filter { it.extension == "apk" || it.extension == "part" }?.forEach { it.delete() }
    }
    private var generation = 0L
    private var job: Job? = null
    private var call: Call? = null
    private var startupHandled = false

    fun startup(enabled: Boolean) {
        if (startupHandled) return
        startupHandled = true
        if (enabled) check(silent = true)
    }

    fun changeSource(url: String?) {
        if (customUrl == url) return
        customUrl = url
        invalidate()
        mutableState.value = UpdateState.Idle
    }

    private fun invalidate() {
        generation++
        job?.cancel()
        call?.cancel()
        call = null
        (state.value as? UpdateState.Ready)?.file?.delete()
    }

    fun check(silent: Boolean = false) {
        when (state.value) {
            is UpdateState.Downloading, is UpdateState.Verifying, UpdateState.Checking -> return
            else -> Unit
        }
        val source = customUrl ?: defaultUrl
        if (source == null) {
            if (!silent) mutableState.value = UpdateState.Failed("未配置更新源，请先设置自定义更新源")
            return
        }
        invalidate()
        val id = generation
        mutableState.value = UpdateState.Checking
        job = scope.launch {
            try {
                val request = updateCall(updateUrl(source, allowLocalHttp = customUrl != null))
                call = request
                val update = withContext(io) { request.execute().use { it.readUpdate() } }
                if (id == generation) {
                    mutableState.value = if (update.newer) UpdateState.Available(update) else UpdateState.Current
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                if (id == generation) mutableState.value = UpdateState.Failed("检查失败，请检查网络或更新源")
            }
        }
    }

    fun cancel() {
        val current = state.value as? UpdateState.Downloading ?: return
        invalidate()
        mutableState.value = UpdateState.Available(current.update)
    }

    fun download() {
        val update = (state.value as? UpdateState.Available)?.update ?: return
        val id = ++generation
        val request = updateCall(update.downloadUrl, download = true)
        call = request
        mutableState.value = UpdateState.Downloading(update, 0)
        job = scope.launch {
            val part = File(directory, "$id.part")
            val apk = File(directory, "$id.apk")
            try {
                withContext(io) {
                    cleanup.await()
                    directory.mkdirs()
                    request.execute().use { response ->
                        require(response.code == 200)
                        val body = requireNotNull(response.body)
                        require(body.contentLength() in listOf(-1L, update.fileSize))
                        part.outputStream().use { output ->
                            update.verifyStream(body.byteStream(), output) { percent ->
                                scope.launch {
                                    if (id == generation && state.value is UpdateState.Downloading) {
                                        mutableState.value = UpdateState.Downloading(update, percent)
                                    }
                                }
                            }
                        }
                    }
                    require(part.renameTo(apk))
                    verify(apk, update)
                }
                if (id == generation) mutableState.value = UpdateState.Ready(update, apk, canInstall(), launch = true)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                if (id == generation) mutableState.value = UpdateState.Available(update, "下载或安装包校验失败，请重试")
            } finally {
                part.delete()
                if ((state.value as? UpdateState.Ready)?.file != apk) apk.delete()
            }
        }
    }

    fun resume() {
        val ready = state.value as? UpdateState.Ready ?: return
        val id = ++generation
        mutableState.value = UpdateState.Verifying(ready.update)
        job = scope.launch {
            try {
                withContext(io) {
                    ready.file.inputStream().use { ready.update.verifyStream(it) }
                    verify(ready.file, ready.update)
                }
                if (id == generation) {
                    mutableState.value = UpdateState.Ready(ready.update, ready.file, canInstall(), false, ready.opened)
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                if (id == generation) mutableState.value = UpdateState.Available(ready.update, "安装包已失效，请重新下载")
            } finally {
                if ((state.value as? UpdateState.Ready)?.file != ready.file) ready.file.delete()
            }
        }
    }

    fun install(ready: UpdateState.Ready, open: (File) -> Unit) {
        if (state.value !== ready) return
        mutableState.value = UpdateState.Ready(ready.update, ready.file, ready.permitted, false, ready.permitted)
        open(ready.file)
    }
}
