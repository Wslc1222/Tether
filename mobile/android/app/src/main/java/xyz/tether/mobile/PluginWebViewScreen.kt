package xyz.tether.mobile

import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.content.MutableContextWrapper
import android.view.ViewGroup
import android.widget.FrameLayout
import android.net.Uri
import android.util.Base64
import android.webkit.*
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.viewinterop.AndroidView
import kotlinx.coroutines.*
import kotlinx.serialization.json.*

internal fun pluginOrigin(id: String): String {
    val digest = java.security.MessageDigest.getInstance("SHA-256").digest(id.encodeToByteArray())
    val label = digest.take(24).joinToString("") { "%02x".format(it) }
    return "https://$label.tether-plugin.local/"
}

internal fun JsonObject.androidTheme(theme: JsonObject): JsonObject {
    val app = obj("app") ?: this
    val local = app.merge {
        for (key in listOf("theme","motion_mode","reduce_motion")) put(key,theme.getValue(key))
    }
    return if (app === this) local else merge { put("app",local) }
}

internal fun TetherColors.webTheme() = buildJsonObject {
    val reduced = !android.animation.ValueAnimator.areAnimatorsEnabled()
    fun Color.hex() = "#%06x".format(toArgb() and 0xffffff)
    put("theme",if (dark) "dark" else "light")
    put("motion_mode",if (reduced) "crisp" else "lively")
    put("reduce_motion",reduced)
    put("css","""
        :root {
          --tether-background: ${canvasBg.hex()}; --tether-foreground: ${textPrimary.hex()};
          --tether-card: ${surfaceBg.hex()}; --tether-card-border: ${hairline.hex()};
          --tether-muted-foreground: ${textSecondary.hex()}; --tether-primary: ${button.hex()};
          --tether-primary-foreground: ${accentFg.hex()}; --tether-secondary: ${insetBg.hex()};
          --tether-link: ${markdownLink.hex()}; --tether-success: ${statusOk.hex()};
          --tether-error: ${statusErr.hex()}; --tether-warning: ${statusWarn.hex()};
          --tether-duration-fast: ${if (reduced) 0 else 100}ms; --tether-duration-normal: ${if (reduced) 0 else 180}ms;
          --tether-ease-enter: ease-out; --tether-ease-move: ease-in-out;
        }
    """.trimIndent())
}

// 页面属于连接代次与插件运行实例。Compose 只接管承载容器，不负责注销页面。
@Composable
internal fun PluginWebViewScreen(page: PluginPage) {
    val error = page.error
    if (error != null) {
        androidx.compose.material3.TextButton({ page.retry() }) {
            androidx.compose.material3.Text("$error · 重试")
        }
        return
    }
    AndroidView(
        factory = { FrameLayout(it) },
        modifier = Modifier.fillMaxSize(),
        onRelease = { page.detach(it) },
        update = { page.attach(it) },
    )
}

internal class PluginPage(
    val owner: WebOwner,
    private val host: MobilePlugins,
    application: Context,
    private val generation: Int,
    initialTheme: JsonObject,
) {
    private val context = MutableContextWrapper(application)
    private val scope = CoroutineScope(host.scope.coroutineContext + SupervisorJob(host.scope.coroutineContext[Job]))
    @Volatile private var theme = initialTheme
    private val view = WebView(context)
    private var page = ""
    private var init: JsonObject? = null
    var loaded by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    private val destroyed = java.util.concurrent.atomic.AtomicBoolean()
    private val origin = pluginOrigin(owner.id)

    private fun currentOwner(): Boolean {
        val c = host.endpoint.state.value
        return !destroyed.get() && c.phase == ConnectionPhase.CONNECTED && c.hostKey == host.host &&
            c.authentication == owner.authentication && c.sessionState.pluginRun(owner.id) == owner.run
    }

    fun attach(container: FrameLayout) {
        if (destroyed.get() || view.parent === container) return
        (view.parent as? ViewGroup)?.removeView(view)
        context.baseContext = container.context
        container.addView(view, ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
    }

    fun detach(container: FrameLayout) {
        if (view.parent !== container) return
        container.removeView(view)
        context.baseContext = container.context.applicationContext
    }

    fun updateTheme(next: JsonObject) {
        if (theme == next) return
        theme = next
        if (page.isNotEmpty()) deliver(buildJsonObject { put("theme", next) })
    }

    fun retry() = host.rebuildWeb(this)

    private fun deliver(data: JsonObject) {
        if (!currentOwner()) return
        val message = data.merge { put("generation",generation); put("page",page) }
        view.evaluateJavascript("window.__tetherHostDeliver?.($message)",null)
    }

    private fun local(uri: Uri) = uri.scheme == "https" && uri.authority == Uri.parse(origin).authority &&
        uri.pathSegments.none { it == ".." }

    @SuppressLint("SetJavaScriptEnabled")
    fun start() {
        view.settings.apply {
            allowContentAccess = false
            allowFileAccess = false
            blockNetworkLoads = true
            javaScriptEnabled = true
        }
        view.addJavascriptInterface(object {
            @JavascriptInterface fun generation() = generation
            @JavascriptInterface fun theme() = theme.toString()
            @JavascriptInterface fun postMessage(text: String) {
                scope.launch {
                    val msg = runCatching { WireJson.parseToJsonElement(text).jsonObject }.getOrNull() ?: return@launch
                    if (!currentOwner() || msg.num("generation") != generation) return@launch
                    if (msg.str("kind") == "hello") {
                        page = msg.str("page")
                        return@launch
                    }
                    val current = msg.str("page")
                    if (current != page || current.isEmpty()) return@launch
                    val result = runCatching {
                        if (msg.str("kind") == "init") requireNotNull(init).androidTheme(theme)
                        else {
                            val response = host.call("webview_rpc",owner.id) {
                                put("method",msg.str("method"))
                                put("params",msg.obj("params") ?: JsonObject(emptyMap()))
                            }
                            if (msg.str("method") == "app.get_state" && response is JsonObject)
                                response.androidTheme(theme) else response
                        }
                    }
                    if (isActive && page == current) deliver(buildJsonObject {
                        put("id",msg["id"] ?: JsonNull)
                        result.fold({ put("result",it) },{ e ->
                            putJsonObject("error") {
                                put("code",(e as? RemoteCallException)?.code ?: "unavailable")
                                put("message",e.message)
                            }
                        })
                    })
                }
            }
        },"TetherNative")
        view.webViewClient = object : WebViewClient() {
            override fun onPageStarted(view: WebView, url: String, favicon: android.graphics.Bitmap?) {
                loaded = false
            }

            override fun onPageFinished(view: WebView, url: String) {
                loaded = local(Uri.parse(url))
            }

            override fun onRenderProcessGone(view: WebView,detail: RenderProcessGoneDetail): Boolean {
                if (!destroyed.get()) {
                    destroy(crashed = true)
                    host.rebuildWeb(this@PluginPage)
                }
                return true
            }

            override fun onReceivedError(view: WebView,request: WebResourceRequest,failure: WebResourceError) {
                if (request.isForMainFrame && !destroyed.get()) error = failure.description.toString()
            }

            override fun onReceivedHttpError(view: WebView,request: WebResourceRequest,response: WebResourceResponse) {
                if (request.isForMainFrame && !destroyed.get()) error = "插件页面加载失败（${response.statusCode}）"
            }

            override fun shouldOverrideUrlLoading(view: WebView,request: WebResourceRequest): Boolean {
                if (local(request.url)) return false
                if (request.isForMainFrame && request.hasGesture() && request.url.scheme in listOf("https","http"))
                    runCatching { context.startActivity(Intent(Intent.ACTION_VIEW,request.url)) }
                return true
            }

            override fun shouldInterceptRequest(view: WebView,request: WebResourceRequest): WebResourceResponse {
                fun denied() = WebResourceResponse("text/plain","utf-8",403,"Forbidden",emptyMap(),null)
                if (!local(request.url) || request.method != "GET") return denied()
                val path = request.url.pathSegments.joinToString("/")
                if (path == "__tether_bridge.js")
                    return WebResourceResponse("application/javascript","utf-8",context.assets.open("plugin-bridge.js"))
                return runCatching {
                    val asset = runBlocking {
                        host.call("read_asset",owner.id) { put("path",path) }.jsonObject
                    }
                    val mime = asset.str("mime_type").substringBefore(';')
                    val bytes = Base64.decode(asset.str("data_base64"),Base64.DEFAULT)
                    val body = if (mime == "text/html") {
                        val html = bytes.decodeToString()
                        val script = """<script src="${origin}__tether_bridge.js"></script>"""
                        val end = Regex("<head\\b[^>]*>",RegexOption.IGNORE_CASE).find(html)?.range?.last?.plus(1) ?: 0
                        html.replaceRange(end,end,script).byteInputStream()
                    } else bytes.inputStream()
                    val csp = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-src 'none'; worker-src 'none'"
                    WebResourceResponse(mime,"utf-8",200,"OK",mapOf("Content-Security-Policy" to csp,"Cache-Control" to "no-store"),body)
                }.getOrElse { denied() }
            }
        }
        scope.launch {
            runCatching {
                host.call("webview_activate", owner.id)
                if (!currentOwner()) return@launch
                init = host.call("webview_init", owner.id).jsonObject
                if (currentOwner()) view.loadUrl(origin + owner.entry)
            }.onFailure { if (isActive) error = it.message ?: "插件页面加载失败" }
        }
        scope.launch {
            host.endpoint.liveEvents.collect { e ->
                if (e.hostKey == host.host && e.frame.event == "plugins.webview_event" && page.isNotEmpty()) {
                    val event = e.frame.payload as PluginEvent
                    if (event.id == owner.id) deliver(buildJsonObject {
                        put("event",event.event)
                        put("params",if (event.event == "app.changed") event.params.androidTheme(theme) else event.params)
                    })
                }
            }
        }
    }

    fun destroy(crashed: Boolean = false) {
        if (!destroyed.compareAndSet(false, true)) return
        scope.cancel()
        (view.parent as? ViewGroup)?.removeView(view)
        if (!crashed) {
            view.stopLoading()
            view.removeJavascriptInterface("TetherNative")
        }
        view.destroy()
    }
}
