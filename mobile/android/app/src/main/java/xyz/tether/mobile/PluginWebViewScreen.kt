package xyz.tether.mobile

import android.annotation.SuppressLint
import android.content.Intent
import android.net.Uri
import android.util.Base64
import android.webkit.*
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalContext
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

private fun TetherColors.webTheme() = buildJsonObject {
    val reduced = !android.animation.ValueAnimator.areAnimatorsEnabled()
    fun Color.hex() = "#%06x".format(toArgb() and 0xffffff)
    put("theme",if (dark) "dark" else "light")
    put("motion_mode",if (reduced) "crisp" else "lively")
    put("reduce_motion",reduced)
    put("css","""
        :root {
          --tether-background: ${canvasBg.hex()}; --tether-foreground: ${textPrimary.hex()};
          --tether-card: ${surfaceBg.hex()}; --tether-card-border: ${hairline.hex()};
          --tether-muted-foreground: ${textSecondary.hex()}; --tether-primary: ${accent.hex()};
          --tether-primary-foreground: ${accentFg.hex()}; --tether-secondary: ${insetBg.hex()};
          --tether-link: ${markdownLink.hex()}; --tether-success: ${statusOk.hex()};
          --tether-error: ${statusErr.hex()}; --tether-warning: ${statusWarn.hex()};
          --tether-duration-fast: ${if (reduced) 0 else 100}ms; --tether-duration-normal: ${if (reduced) 0 else 180}ms;
          --tether-ease-enter: ease-out; --tether-ease-move: ease-in-out;
        }
    """.trimIndent())
}

@Composable
internal fun PluginWebViewScreen(p: PluginSummary,host: MobilePlugins) {
    var generation by remember(p.id) { mutableIntStateOf(1) }
    DisposableEffect(p.id) {
        onDispose { host.runRpc { host.call("webview_activate",null) } }
    }
    key(p.id,generation) {
        PluginPage(p,host,generation) { generation++ }
    }
}

@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun PluginPage(p: PluginSummary,host: MobilePlugins,generation: Int,rebuild: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val theme by rememberUpdatedState(TetherPalette.webTheme())
    val view = remember(p.id) { WebView(context) }
    var page by remember { mutableStateOf("") }
    var init by remember { mutableStateOf<JsonObject?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    val destroyed = remember { java.util.concurrent.atomic.AtomicBoolean() }
    fun deliver(data: JsonObject) {
        if (destroyed.get()) return
        val message = data.merge { put("generation",generation); put("page",page) }
        view.evaluateJavascript("window.__tetherHostDeliver?.($message)",null)
    }
    val origin = remember(p.id) { pluginOrigin(p.id) }
    fun local(uri: Uri) = uri.scheme == "https" && uri.authority == Uri.parse(origin).authority &&
        uri.pathSegments.none { it == ".." }
    DisposableEffect(view) {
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
                    if (msg.str("kind") == "hello") {
                        page = msg.str("page")
                        return@launch
                    }
                    val current = msg.str("page")
                    val result = runCatching {
                        if (msg.str("kind") == "init") requireNotNull(init).androidTheme(theme)
                        else {
                            val response = host.call("webview_rpc",p.id) {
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
            override fun onRenderProcessGone(view: WebView,detail: RenderProcessGoneDetail): Boolean {
                if (destroyed.compareAndSet(false,true)) {
                    scope.cancel()
                    (view.parent as? android.view.ViewGroup)?.removeView(view)
                    view.destroy()
                    rebuild()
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
                        host.call("read_asset",p.id) { put("path",path) }.jsonObject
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
        onDispose {
            if (destroyed.compareAndSet(false,true)) {
                view.stopLoading()
                view.removeJavascriptInterface("TetherNative")
                view.destroy()
            }
        }
    }
    LaunchedEffect(view) {
        runCatching {
            host.call("webview_activate",p.id)
            init = host.call("webview_init",p.id).jsonObject
            if (!destroyed.get()) view.loadUrl(origin + p.webview?.str("entry"))
        }.onFailure { if (isActive) error = it.message ?: "插件页面加载失败" }
    }
    LaunchedEffect(theme,page) {
        if (page.isNotEmpty()) deliver(buildJsonObject { put("theme",theme) })
    }
    LaunchedEffect(view) {
        host.endpoint.liveEvents.collect { e ->
            if (e.hostKey == host.host && e.frame.event == "plugins.webview_event" && page.isNotEmpty()) {
                val event = e.frame.payload as PluginEvent
                if (event.id == p.id) deliver(buildJsonObject {
                    put("event",event.event)
                    put("params",if (event.event == "app.changed") event.params.androidTheme(theme) else event.params)
                })
            }
        }
    }
    if (error == null) AndroidView({ view },Modifier.fillMaxSize())
    else androidx.compose.material3.TextButton(rebuild) {
        androidx.compose.material3.Text("$error · 重试")
    }
}
