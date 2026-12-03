package xyz.tether.mobile

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.exclude
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.core.view.WindowCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val app by lazy { (application as TetherApplication).container }
    private var pairingLink by mutableStateOf<String?>(null)
    private var sessionTarget by mutableStateOf<SessionTarget?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.auto(android.graphics.Color.TRANSPARENT, android.graphics.Color.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.auto(android.graphics.Color.TRANSPARENT, android.graphics.Color.TRANSPARENT),
        )
        if (savedInstanceState == null) handleLaunch(intent)
        setContent {
            val settings by app.settings.collectAsStateWithLifecycle()
            TetherTheme(settings.appearance) {
                val dark = TetherPalette.dark
                SideEffect {
                    val controller = WindowCompat.getInsetsController(window, window.decorView)
                    controller.isAppearanceLightStatusBars = !dark
                    controller.isAppearanceLightNavigationBars = !dark
                }
                Home(settings)
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleLaunch(intent)
    }

    private fun handleLaunch(intent: Intent) {
        val uri = intent.data ?: return
        if (!uri.scheme.equals("tether", ignoreCase = true)) return
        when (intent.action) {
            Intent.ACTION_VIEW -> if (uri.host.equals("pair", ignoreCase = true)) {
                sessionTarget = null
                pairingLink = uri.toString()
            }
            SessionNotifications.OPEN_SESSION -> if (uri.host == "session") {
                val host = uri.getQueryParameter("host")?.takeIf(String::isNotBlank) ?: return
                val session = uri.getQueryParameter("id")?.takeIf(String::isNotBlank) ?: return
                pairingLink = null
                sessionTarget = SessionTarget(host, session)
            }
        }
    }

    @Composable
    private fun Home(settings: AppSettings) {
        val endpoint = app.endpoint
        val connection by endpoint.state.collectAsStateWithLifecycle()
        val hosts by endpoint.hosts.collectAsStateWithLifecycle()
        val hostsLoaded by endpoint.hostsLoaded.collectAsStateWithLifecycle()
        val statuses by endpoint.hostStatuses.collectAsStateWithLifecycle()
        val storageError by endpoint.storageError.collectAsStateWithLifecycle()
        val scope = rememberCoroutineScope()
        val snackbars = remember { SnackbarHostState() }
        val listState = rememberSaveableStateHolder()
        val onError: (String) -> Unit = { message -> scope.launch { snackbars.showSnackbar(message) } }
        var tab by rememberSaveable { mutableStateOf(TetherTab.Sessions) }
        var pickingHost by rememberSaveable { mutableStateOf(false) }
        var creatingSession by rememberSaveable { mutableStateOf(false) }
        var detailId by rememberSaveable { mutableStateOf<String?>(null) }
        var detailHost by rememberSaveable { mutableStateOf<String?>(null) }

        fun openSession(hostKey: String, sessionId: String) {
            tab = TetherTab.Sessions
            detailHost = hostKey
            detailId = sessionId
            pickingHost = false
            creatingSession = false
        }

        val onReconnect = hosts.firstOrNull { it.key == connection.hostKey }?.let { host -> { app.connect(host) } }
        LaunchedEffect(hostsLoaded, sessionTarget) {
            if (!hostsLoaded) return@LaunchedEffect
            val target = sessionTarget
            if (target != null) {
                sessionTarget = null
                val host = hosts.firstOrNull { it.key == target.hostKey }
                if (host == null) {
                    onError("此通知对应的主机已移除，请重新配对。")
                } else {
                    if (endpoint.state.value.hostKey != host.key ||
                        endpoint.state.value.phase == ConnectionPhase.ERROR
                    ) app.connect(host)
                    openSession(host.key, target.sessionId)
                }
            } else if (endpoint.state.value.hostKey == null && !pickingHost && pairingLink == null) {
                hosts.firstOrNull { it.key == app.selectedHostKey }?.let(app::connect)
            }
        }

        val showPicker = pickingHost || pairingLink != null || connection.hostKey == null
        val currentDetail = detailId?.takeIf { !showPicker && connection.hostKey == detailHost }
        val closeDetail = { detailId = null }
        BackHandler(showPicker && connection.hostKey != null || currentDetail != null || tab != TetherTab.Sessions) {
            when {
                showPicker && connection.hostKey != null -> pickingHost = false
                currentDetail != null -> closeDetail()
                else -> tab = TetherTab.Sessions
            }
        }

        fun enableNotifications() {
            if (app.notifications.available()) {
                app.updateSettings { it.copy(notificationsEnabled = true) }
            } else {
                scope.launch {
                    val result = snackbars.showSnackbar("请在系统设置中允许 Tether 通知。", actionLabel = "系统设置")
                    if (result == SnackbarResult.ActionPerformed) {
                        startActivity(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, packageName))
                    }
                }
            }
        }
        val requestNotifications = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
            enableNotifications()
        }

        Scaffold(
            modifier = Modifier.fillMaxSize(),
            containerColor = TetherPalette.canvasBg,
            contentWindowInsets = WindowInsets.safeDrawing.exclude(WindowInsets.ime),
            snackbarHost = { SnackbarHost(snackbars) },
            bottomBar = {
                if (!showPicker && currentDetail == null) TetherBottomBar(
                    selected = tab,
                    onSelect = { tab = it },
                    pendingCount = connection.sessionState.pendingCount,
                    hostOnline = connection.phase == ConnectionPhase.CONNECTED,
                )
            },
        ) { padding ->
            Box(Modifier.fillMaxSize().padding(padding).consumeWindowInsets(padding)) {
                when {
                    showPicker -> HostPicker(
                        endpoint = endpoint,
                        hosts = hosts,
                        statuses = statuses,
                        ready = hostsLoaded,
                        storageError = storageError,
                        initialPairing = pairingLink,
                        onPairingRead = {
                            pickingHost = true
                            detailId = null
                            creatingSession = false
                            pairingLink = null
                        },
                        onConnect = { host ->
                            app.connect(host)
                            pickingHost = false
                            detailId = null
                            tab = TetherTab.Sessions
                        },
                        onError = onError,
                        onBack = if (connection.hostKey != null) ({ pickingHost = false }) else null,
                    )
                    currentDetail != null -> key(detailHost, currentDetail) {
                        SessionDetail(currentDetail, endpoint, onBack = closeDetail, onError = onError)
                    }
                    else -> when (tab) {
                        TetherTab.Sessions -> listState.SaveableStateProvider(connection.hostKey.orEmpty()) {
                            SessionList(
                                connection = connection,
                                onSelectHost = { pickingHost = true },
                                onNewSession = { creatingSession = true },
                                onOpenSession = { id -> connection.hostKey?.let { openSession(it, id) } },
                                onRetry = onReconnect,
                            )
                        }
                        TetherTab.Host -> HostStatusScreen(
                            endpoint = endpoint,
                            notificationsEnabled = settings.notificationsEnabled,
                            onNotificationsChanged = { enabled ->
                                when {
                                    !enabled -> app.updateSettings { it.copy(notificationsEnabled = false) }
                                    Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) !=
                                        PackageManager.PERMISSION_GRANTED -> requestNotifications.launch(Manifest.permission.POST_NOTIFICATIONS)
                                    else -> enableNotifications()
                                }
                            },
                            onPickHost = { pickingHost = true },
                            onError = onError,
                            onReconnect = onReconnect,
                        )
                        TetherTab.Settings -> SettingsScreen(
                            endpoint = endpoint,
                            appearance = settings.appearance,
                            onAppearanceChanged = { appearance -> app.updateSettings { it.copy(appearance = appearance) } },
                            deviceName = settings.deviceName,
                            onDeviceNameChanged = { name -> app.updateSettings { it.copy(deviceName = name) } },
                            reconnectEnabled = settings.reconnectEnabled,
                            onReconnectChanged = { enabled -> app.updateSettings { it.copy(reconnectEnabled = enabled) } },
                            onError = onError,
                        )
                    }
                }
            }
        }

        if (creatingSession && !showPicker) NewSessionSheet(
            endpoint = endpoint,
            onDismiss = { creatingSession = false },
            onCreated = { id -> connection.hostKey?.let { openSession(it, id) } },
            onError = onError,
        )
    }
}
