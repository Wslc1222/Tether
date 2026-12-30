package xyz.tether.mobile

import android.app.Application
import android.content.Context
import android.os.Build
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

class TetherApplication : Application() {
    internal val container by lazy { AppContainer(this) }
}

internal data class AppSettings(
    val appearance: Appearance,
    val deviceName: String,
    val reconnectEnabled: Boolean,
    val notificationsEnabled: Boolean,
    val autoCheckUpdates: Boolean,
    val customUpdateUrl: String?,
)

internal class AppContainer(context: Context) {
    private val preferences = context.getSharedPreferences("tether-settings", Context.MODE_PRIVATE)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val _settings = MutableStateFlow(
        AppSettings(
            appearance = Appearance.entries.firstOrNull { it.name == preferences.getString("appearance", null) }
                ?: Appearance.System,
            deviceName = preferences.getString("device-name", null) ?: Build.MODEL.ifBlank { "Android" },
            reconnectEnabled = preferences.getBoolean("auto-reconnect", true),
            autoCheckUpdates = preferences.getBoolean("autoCheckUpdates", true),
            customUpdateUrl = preferences.getString("customUpdateUrl", null),
            notificationsEnabled = preferences.getBoolean("notifications-enabled", false),
        ),
    )
    val settings = _settings.asStateFlow()
    val updater = AppUpdater(
        scope, context.cacheDir.resolve("updates"), settings.value.customUpdateUrl,
        context::verifyUpdate, context.packageManager::canRequestPackageInstalls,
    )
    val selectedHostKey: String? get() = preferences.getString("selected-host", null)
    val endpoint = RelayMacEndpoint(
        context,
        scope,
        deviceName = { _settings.value.deviceName },
        reconnectEnabled = { _settings.value.reconnectEnabled },
    )
    val notifications = SessionNotifications(context)

    init {
        scope.launch {
            endpoint.liveEvents.collect { (hostKey, frame) ->
                val connection = endpoint.state.value
                if (_settings.value.notificationsEnabled && connection.hostKey == hostKey) {
                    notifications.onEvent(connection, frame)
                }
            }
        }
    }

    fun connect(host: SavedHost, force: Boolean = false) {
        preferences.edit().putString("selected-host", host.key).apply()
        endpoint.connect(host, force)
    }

    fun pins(host: String) = decodePins(preferences.getString("pins:${host.stableHostId()}", null))

    fun savePins(host: String, pins: List<String>) {
        preferences.edit().putString("pins:${host.stableHostId()}", encodePins(pins)).apply()
    }

    fun lastSession(hostKey: String): String? = preferences.getString("last-session:$hostKey", null)

    fun rememberSession(hostKey: String, sessionId: String?) {
        preferences.edit().putString("last-session:$hostKey", sessionId).apply()
    }

    fun drawerExpansion(hostKey: String): Map<String, Boolean> =
        preferences.getStringSet("drawer-expansion:$hostKey", emptySet()).orEmpty().associate {
            it.drop(1) to (it.startsWith("+"))
        }

    fun setDrawerExpansion(hostKey: String, expansion: Map<String, Boolean>) {
        val entries = expansion.mapTo(mutableSetOf()) { (key, expanded) -> (if (expanded) "+" else "-") + key }
        preferences.edit().putStringSet("drawer-expansion:$hostKey", entries).apply()
    }

    fun updateSettings(update: (AppSettings) -> AppSettings) {
        val previous = _settings.value
        val next = update(previous)
        if (previous == next) return
        preferences.edit().putString("appearance", next.appearance.name)
            .putString("device-name", next.deviceName)
            .putBoolean("auto-reconnect", next.reconnectEnabled)
            .putBoolean("notifications-enabled", next.notificationsEnabled)
            .putBoolean("autoCheckUpdates", next.autoCheckUpdates)
            .putString("customUpdateUrl", next.customUpdateUrl)
            .apply()
        updater.changeSource(next.customUpdateUrl)
        _settings.value = next
        if (previous.notificationsEnabled && !next.notificationsEnabled) notifications.clear()
    }
}

// 旧通知与偏好键都使用 <relay 根地址>/<host_id>。
internal fun String.stableHostId() = substringAfterLast('/')

internal fun android.content.SharedPreferences.migrateHostKeys(hosts: List<SavedHost>) {
    val selected = getString("selected-host", null)
    val edits = edit()
    if (selected != null && '/' in selected) edits.putString("selected-host", selected.stableHostId())
    for (host in hosts) {
        val old = "${host.relay}/${host.hostId}"
        val session = "last-session:${host.key}"
        val drawer = "drawer-expansion:${host.key}"
        if (!contains(session) && contains("last-session:$old"))
            edits.putString(session, getString("last-session:$old", null)).remove("last-session:$old")
        if (!contains(drawer) && contains("drawer-expansion:$old"))
            edits.putStringSet(drawer, getStringSet("drawer-expansion:$old", null)).remove("drawer-expansion:$old")
    }
    check(edits.commit()) { "无法迁移主机偏好" }
}

internal fun encodePins(ids: List<String>) = ids.distinct().take(2).joinToString("\n")
internal fun decodePins(raw: String?) = raw?.lines()?.filter(String::isNotBlank)?.distinct()?.take(2)
