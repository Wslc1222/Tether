package xyz.tether.mobile

import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.FileProvider
import okio.ByteString.Companion.toByteString
import java.io.File

internal data class UpdatePackage(
    val name: String,
    val versionCode: Long,
    val minSdk: Int,
    val signers: Set<String>,
)

internal fun currentSigners(sdk: Int, multiple: Boolean, certificates: List<String>): Set<String> =
    if (sdk >= 28 && !multiple) certificates.takeLast(1).toSet() else certificates.toSet()

internal fun UpdateManifest.verifyPackage(apk: UpdatePackage, installed: Set<String>, sdk: Int) {
    require(apk.name == BuildConfig.APPLICATION_ID)
    require(newer && apk.versionCode == versionCode.toLong())
    require(apk.minSdk <= sdk && (minSdk == null || minSdk <= sdk))
    require(apk.signers.isNotEmpty() && apk.signers == installed)
    require(signerSha256 == null || signerSha256.containsAll(apk.signers))
}

@Suppress("DEPRECATION")
internal fun Context.verifyUpdate(file: File, manifest: UpdateManifest) {
    val sdk = Build.VERSION.SDK_INT
    val flags = if (sdk >= 28) PackageManager.GET_SIGNING_CERTIFICATES else PackageManager.GET_SIGNATURES
    fun PackageInfo.signers(): Set<String> {
        val info = if (sdk >= 28) requireNotNull(signingInfo) else null
        val multiple = info?.hasMultipleSigners() == true
        val certificates = when {
            info == null -> signatures
            multiple -> info.apkContentsSigners
            else -> info.signingCertificateHistory
        }
        return currentSigners(sdk, multiple, certificates.orEmpty().map {
            it.toByteArray().toByteString().sha256().hex()
        })
    }
    val archive = requireNotNull(packageManager.getPackageArchiveInfo(file.absolutePath, flags))
    val installed = packageManager.getPackageInfo(BuildConfig.APPLICATION_ID, flags)
    manifest.verifyPackage(UpdatePackage(
        archive.packageName,
        if (sdk >= 28) archive.longVersionCode else archive.versionCode.toLong(),
        requireNotNull(archive.applicationInfo).minSdkVersion,
        archive.signers(),
    ), installed.signers(), sdk)
}

internal fun Context.openUpdateInstaller(file: File) {
    val intent = if (packageManager.canRequestPackageInstalls()) {
        val uri = FileProvider.getUriForFile(this, "${BuildConfig.APPLICATION_ID}.update.fileprovider", file)
        Intent(Intent.ACTION_VIEW).setDataAndType(uri, "application/vnd.android.package-archive")
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    } else {
        Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:$packageName"))
    }
    startActivity(intent)
}
