import java.net.URI
import java.util.Properties
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
    id("org.jetbrains.kotlin.plugin.serialization")
}

android {
    namespace = "xyz.tether.mobile"
    compileSdk = 36
    buildToolsVersion = "35.0.0"

    // 本机已有调试证书时，切换 ANDROID_USER_HOME 不应改变 APK 的签名身份。
    val userDebugKey = file("${System.getProperty("user.home")}/.android/debug.keystore")
    if (userDebugKey.isFile) {
        signingConfigs.getByName("debug").storeFile = userDebugKey
    }

    fun signingValue(key: String, fallback: String) =
        providers.environmentVariable(key).orElse(providers.gradleProperty(key)).getOrElse(fallback)

    val releaseKey = file(signingValue("TETHER_ANDROID_KEYSTORE", userDebugKey.absolutePath))
    signingConfigs.create("release") {
        storeFile = releaseKey
        storePassword = signingValue("TETHER_ANDROID_KEYSTORE_PASSWORD", "android")
        keyAlias = signingValue("TETHER_ANDROID_KEY_ALIAS", "androiddebugkey")
        keyPassword = signingValue("TETHER_ANDROID_KEY_PASSWORD", "android")
    }
    buildTypes.getByName("release") {
        isDebuggable = false
        signingConfig = signingConfigs.getByName("release")
    }
    // 在任何任务（包括可能自动创建调试证书的任务）执行前确认分发密钥存在。
    gradle.taskGraph.whenReady {
        if (allTasks.any { it.project == project && it.name.contains("Release") } && !releaseKey.isFile) {
            throw GradleException("找不到固定的 Release 签名文件 $releaseKey，请恢复原证书或设置 TETHER_ANDROID_KEYSTORE")
        }
    }

    val defaultUpdateUrl = providers.environmentVariable("TETHER_ANDROID_DEFAULT_UPDATE_URL").orNull
        ?: providers.gradleProperty("tether.defaultUpdateUrl").orNull
        ?: listOf(file("local.properties"), rootProject.file("local.properties")).firstNotNullOfOrNull { local ->
            if (!local.isFile) return@firstNotNullOfOrNull null
            val properties = Properties()
            local.inputStream().use { properties.load(it) }
            properties.getProperty("tether.defaultUpdateUrl")
        }.orEmpty()
    if (defaultUpdateUrl.isNotEmpty()) {
        val url = runCatching { URI(defaultUpdateUrl) }.getOrNull()
        require(defaultUpdateUrl.startsWith("https://") && url?.host != null &&
            url.rawUserInfo == null && url.rawFragment == null && url.port in -1..65535 && url.port != 0 &&
            defaultUpdateUrl.none { it == '"' || it == '\'' || it.isWhitespace() || it.isISOControl() }
        ) { "默认更新源必须是有效的 HTTPS 地址，不能含凭据、片段、引号、空白或控制字符" }
    }

    defaultConfig {
        applicationId = "xyz.tether.mobile"
        minSdk = 26
        targetSdk = 36
        versionCode = 2
        versionName = "0.1.0"
        buildConfigField("String", "DEFAULT_UPDATE_URL", "\"$defaultUpdateUrl\"")
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

kotlin {
    compilerOptions.jvmTarget.set(JvmTarget.JVM_17)
}

dependencies {
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.compose.foundation:foundation:1.8.2")
    implementation("androidx.compose.material3:material3:1.3.2")
    implementation("androidx.compose.material:material-icons-core:1.6.0")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.8.5")
    implementation("androidx.camera:camera-camera2:1.4.2")
    implementation("androidx.camera:camera-lifecycle:1.4.2")
    implementation("androidx.camera:camera-view:1.4.2")
    implementation("com.google.zxing:core:3.5.2")
    implementation("com.squareup.okhttp3:okhttp:4.12.1")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.8.0")
    implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.8.1")
    testImplementation("com.squareup.okhttp3:mockwebserver:4.12.1")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:1.10.2")
}
