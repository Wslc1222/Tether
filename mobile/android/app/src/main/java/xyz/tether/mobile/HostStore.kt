package xyz.tether.mobile

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import java.io.File
import java.io.FileNotFoundException
import java.security.KeyStore
import java.util.UUID
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlinx.serialization.Serializable

@Serializable
data class SavedHost(
    val relay: String,
    val hostId: String,
    val access: String?,
    val deviceToken: String,
    val hostInfo: HostInfo,
) {
    val key: String get() = "$relay/$hostId"

    override fun toString(): String = "SavedHost(key=$key, hostName=${hostInfo.hostName})"
}

internal class HostStore(context: Context) {
    private val file = AtomicFile(File(context.noBackupFilesDir, "paired-hosts.enc"))
    private val preferences = context.getSharedPreferences("relay-device", Context.MODE_PRIVATE)
    private val key by lazy {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        store.getKey(KEY_ALIAS, null) as? SecretKey ?: KeyGenerator.getInstance(
            KeyProperties.KEY_ALGORITHM_AES,
            "AndroidKeyStore",
        ).run {
            init(
                KeyGenParameterSpec.Builder(
                    KEY_ALIAS,
                    KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
                ).setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256)
                    .build(),
            )
            generateKey()
        }
    }

    val deviceId: String by lazy {
        preferences.getString("device-id", null) ?: UUID.randomUUID().toString().also { id ->
            check(preferences.edit().putString("device-id", id).commit()) { "无法保存本机设备 ID" }
        }
    }

    fun load(): List<SavedHost> {
        val bytes = try {
            file.readFully()
        } catch (missing: FileNotFoundException) {
            if (file.baseFile.exists()) throw missing
            return emptyList()
        }
        check(bytes.size > IV_SIZE) { "主机配置文件损坏" }
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, bytes, 0, IV_SIZE))
        val plain = cipher.doFinal(bytes, IV_SIZE, bytes.size - IV_SIZE)
        return WireJson.decodeFromString(plain.decodeToString())
    }

    fun save(hosts: List<SavedHost>) {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key)
        val encrypted = cipher.doFinal(WireJson.encodeToString(hosts).encodeToByteArray())
        val output = file.startWrite()
        try {
            output.write(cipher.iv)
            output.write(encrypted)
            file.finishWrite(output)
        } catch (failure: Exception) {
            file.failWrite(output)
            throw failure
        }
    }

    private companion object {
        const val KEY_ALIAS = "tether.paired-hosts.v1"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val IV_SIZE = 12
    }
}
