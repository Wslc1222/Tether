package xyz.tether.mobile

import android.content.ContentResolver
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.graphics.Matrix
import android.media.ExifInterface
import android.net.Uri
import android.os.Build
import android.util.Base64
import java.io.ByteArrayOutputStream
import java.io.IOException
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

internal suspend fun encodeUploadImage(resolver: ContentResolver, uri: Uri): String =
    withContext(Dispatchers.IO) {
        val maxEdge = 1280
        val decoded = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            val source = ImageDecoder.createSource(resolver, uri)
            ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
                val width = info.size.width
                val height = info.size.height
                val scale = maxEdge.toFloat() / maxOf(width, height)
                if (scale < 1f) {
                    decoder.setTargetSize(
                        (width * scale).roundToInt().coerceAtLeast(1),
                        (height * scale).roundToInt().coerceAtLeast(1),
                    )
                }
                decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            }
        } else {
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            resolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it, null, bounds) }
            val originalEdge = maxOf(bounds.outWidth, bounds.outHeight)
            if (originalEdge <= 0) throw IOException("无法读取所选图片")
            var sample = 1
            while (originalEdge / (sample * 2) >= maxEdge) sample *= 2
            val options = BitmapFactory.Options().apply { inSampleSize = sample }
            resolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it, null, options) }
                ?: throw IOException("无法读取所选图片")
        }
        var scaled = decoded
        var oriented = decoded
        try {
            val scale = maxEdge.toFloat() / maxOf(decoded.width, decoded.height)
            if (scale < 1f) {
                scaled = Bitmap.createScaledBitmap(
                    decoded,
                    (decoded.width * scale).roundToInt().coerceAtLeast(1),
                    (decoded.height * scale).roundToInt().coerceAtLeast(1),
                    true,
                )
                if (scaled !== decoded) decoded.recycle()
            }
            oriented = scaled
            if (Build.VERSION.SDK_INT in Build.VERSION_CODES.N until Build.VERSION_CODES.P) {
                val orientation = resolver.openInputStream(uri)?.use { stream ->
                    try {
                        ExifInterface(stream).getAttributeInt(
                            ExifInterface.TAG_ORIENTATION,
                            ExifInterface.ORIENTATION_NORMAL,
                        )
                    } catch (_: IOException) {
                        ExifInterface.ORIENTATION_NORMAL
                    }
                }
                val transform = Matrix()
                when (orientation) {
                    ExifInterface.ORIENTATION_FLIP_HORIZONTAL -> transform.setScale(-1f, 1f)
                    ExifInterface.ORIENTATION_ROTATE_180 -> transform.setRotate(180f)
                    ExifInterface.ORIENTATION_FLIP_VERTICAL -> transform.setScale(1f, -1f)
                    ExifInterface.ORIENTATION_TRANSPOSE -> {
                        transform.setRotate(90f)
                        transform.postScale(-1f, 1f)
                    }
                    ExifInterface.ORIENTATION_ROTATE_90 -> transform.setRotate(90f)
                    ExifInterface.ORIENTATION_TRANSVERSE -> {
                        transform.setRotate(-90f)
                        transform.postScale(-1f, 1f)
                    }
                    ExifInterface.ORIENTATION_ROTATE_270 -> transform.setRotate(-90f)
                }
                if (!transform.isIdentity) {
                    oriented = Bitmap.createBitmap(
                        scaled, 0, 0, scaled.width, scaled.height, transform, true,
                    )
                    if (oriented !== scaled) scaled.recycle()
                }
            }
            val bytes = ByteArrayOutputStream()
            if (!oriented.compress(Bitmap.CompressFormat.JPEG, 80, bytes)) {
                throw IOException("无法压缩所选图片")
            }
            Base64.encodeToString(bytes.toByteArray(), Base64.NO_WRAP)
        } finally {
            if (oriented !== scaled && !scaled.isRecycled) scaled.recycle()
            if (!oriented.isRecycled) oriented.recycle()
        }
    }
