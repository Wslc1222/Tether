package xyz.tether.mobile

import android.os.SystemClock
import androidx.camera.core.CameraSelector
import androidx.camera.core.CameraState
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import androidx.lifecycle.LiveData
import androidx.lifecycle.Observer
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.MultiFormatReader
import com.google.zxing.NotFoundException
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.common.HybridBinarizer
import java.util.concurrent.Executors

@Composable
internal fun QrScanner(
    onBack: () -> Unit,
    onPaste: () -> Unit,
    onManual: () -> Unit,
    onResult: (String, PairingRequest) -> Unit,
    onError: (String) -> Unit,
) {
    val context = LocalContext.current
    val owner = LocalLifecycleOwner.current
    val reportResult by rememberUpdatedState(onResult)
    val reportError by rememberUpdatedState(onError)
    val previewView = remember(context) {
        PreviewView(context).apply { implementationMode = PreviewView.ImplementationMode.COMPATIBLE }
    }
    var streaming by remember(previewView) { mutableStateOf(false) }
    var invalidCode by remember(previewView) { mutableStateOf(false) }

    DisposableEffect(owner, previewView) {
        val mainExecutor = ContextCompat.getMainExecutor(context)
        val analyzerExecutor = Executors.newSingleThreadExecutor()
        val providerFuture = ProcessCameraProvider.getInstance(context)
        val preview = Preview.Builder().build().also { it.setSurfaceProvider(previewView.surfaceProvider) }
        val analysis = ImageAnalysis.Builder()
            .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
            .build()
        val streamObserver = Observer<PreviewView.StreamState> {
            streaming = it == PreviewView.StreamState.STREAMING
        }
        previewView.previewStreamState.observe(owner, streamObserver)
        val cameraObserver = Observer<CameraState> { camera ->
            if (camera.error != null) reportError("无法使用相机，可粘贴配对链接或手动输入。")
        }
        var provider: ProcessCameraProvider? = null
        var cameraState: LiveData<CameraState>? = null
        var disposed = false
        providerFuture.addListener({
            if (disposed) return@addListener
            runCatching {
                val cameras = providerFuture.get().also { provider = it }
                val selector = if (cameras.hasCamera(CameraSelector.DEFAULT_BACK_CAMERA)) {
                    CameraSelector.DEFAULT_BACK_CAMERA
                } else {
                    CameraSelector.DEFAULT_FRONT_CAMERA
                }
                cameras.bindToLifecycle(owner, selector, preview, analysis)
                    .cameraInfo.cameraState.also { cameraState = it }.observe(owner, cameraObserver)
            }.onFailure {
                reportError("无法打开相机，可粘贴配对链接或手动输入。")
            }
        }, mainExecutor)

        val reader = MultiFormatReader().apply {
            setHints(mapOf(
                DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE),
                DecodeHintType.ALSO_INVERTED to true,
            ))
        }
        var luminance = ByteArray(0)
        var lastFrame: Long? = null
        var accepted = false
        var invalidReported = false
        analysis.setAnalyzer(analyzerExecutor) { image ->
            try {
                val now = SystemClock.elapsedRealtime()
                if (accepted || lastFrame?.let { now - it < 120 } == true) return@setAnalyzer
                lastFrame = now

                val width = image.width
                val height = image.height
                val y = image.planes[0]
                val buffer = y.buffer
                val byteCount = width * height
                if (luminance.size != byteCount) luminance = ByteArray(byteCount)
                if (y.rowStride == width) {
                    buffer.get(luminance)
                } else {
                    val start = buffer.position()
                    for (row in 0 until height) {
                        buffer.position(start + row * y.rowStride)
                        buffer.get(luminance, row * width, width)
                    }
                }
                val source = PlanarYUVLuminanceSource(luminance, width, height, 0, 0, width, height, false)
                val link = reader.decodeWithState(BinaryBitmap(HybridBinarizer(source))).text
                val request = runCatching { PairingRequest.parse(link) }.getOrNull()
                if (request != null) {
                    accepted = true
                    mainExecutor.execute { if (!disposed) reportResult(link, request) }
                } else if (!invalidReported) {
                    invalidReported = true
                    mainExecutor.execute { if (!disposed) invalidCode = true }
                }
            } catch (_: NotFoundException) {
                // Frames without a readable QR code are expected.
            } finally {
                image.close()
            }
        }

        onDispose {
            disposed = true
            cameraState?.removeObserver(cameraObserver)
            previewView.previewStreamState.removeObserver(streamObserver)
            analysis.clearAnalyzer()
            provider?.unbind(preview, analysis)
            analyzerExecutor.shutdown()
        }
    }

    Column(
        Modifier.fillMaxSize().background(TetherPalette.canvasBg).verticalScroll(rememberScrollState()),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            TouchIconButton(onClick = onBack) {
                Icon(
                    Icons.AutoMirrored.Filled.ArrowBack,
                    contentDescription = "返回主机列表",
                    tint = TetherPalette.textPrimary,
                )
            }
            Text("扫描配对二维码", style = MaterialTheme.typography.titleLarge, color = TetherPalette.textPrimary)
        }
        Column(
            Modifier.padding(horizontal = 20.dp, vertical = 12.dp).widthIn(max = 420.dp).fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(12.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Box(
                Modifier.fillMaxWidth().aspectRatio(1f).clip(MaterialTheme.shapes.large)
                    .background(TetherPalette.insetBg),
                contentAlignment = Alignment.Center,
            ) {
                AndroidView(factory = { previewView }, modifier = Modifier.fillMaxSize())
                if (streaming) {
                    Canvas(Modifier.fillMaxSize(0.74f)) {
                        val radius = CornerRadius(12.dp.toPx())
                        drawRoundRect(Color.Black.copy(alpha = 0.5f), cornerRadius = radius, style = Stroke(5.dp.toPx()))
                        drawRoundRect(Color.White, cornerRadius = radius, style = Stroke(2.dp.toPx()))
                    }
                } else {
                    CircularProgressIndicator(color = TetherPalette.accent)
                }
            }
            Text(
                if (invalidCode) "二维码不含有效的 Tether 配对链接，请重新对准 Mac 上的配对二维码。"
                else "将 Mac 端「设置 → 插件设置 → 手机远控」中的配对二维码对准取景框。",
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                style = MaterialTheme.typography.bodyMedium,
                color = if (invalidCode) TetherPalette.errorText else TetherPalette.textSecondary,
                textAlign = TextAlign.Center,
            )
            OutlinedButton(
                onClick = onPaste,
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                shape = MaterialTheme.shapes.medium,
            ) { Text("粘贴配对链接") }
            TextButton(
                onClick = onManual,
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
            ) { Text("手动输入") }
        }
    }
}
