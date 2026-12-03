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
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.exclude
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.rememberDrawerState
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
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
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
        val savedContent = rememberSaveableStateHolder()
        val drawer = rememberDrawerState(DrawerValue.Closed)
        val onError: (String) -> Unit = { message -> scope.launch { snackbars.showSnackbar(message) } }
        var page by rememberSaveable { mutableStateOf(HomePage.Conversation) }
        var detailId by rememberSaveable { mutableStateOf<String?>(null) }
        var selectionHost by rememberSaveable { mutableStateOf<String?>(null) }
        var draftWorkspace by rememberSaveable { mutableStateOf<String?>(null) }
        var draftVersion by rememberSaveable { mutableStateOf(0) }
        var resolvedTarget by rememberSaveable { mutableStateOf(false) }
        var restoring by remember { mutableStateOf(false) }
        val hostKey = connection.hostKey
        val state = connection.sessionState

        fun openSession(key: String, id: String) {
            selectionHost = key
            detailId = id
            resolvedTarget = true
            page = HomePage.Conversation
            app.rememberSession(key, id)
            scope.launch { drawer.close() }
        }

        fun newSession(workspaceId: String?) {
            selectionHost = hostKey
            detailId = null
            resolvedTarget = true
            draftWorkspace = workspaceId
            draftVersion++
            page = HomePage.Conversation
            scope.launch { drawer.close() }
        }

        fun navigate(destination: HomePage) {
            page = destination
            scope.launch { drawer.close() }
        }

        val onReconnect = hosts.firstOrNull { it.key == hostKey }?.let { host -> { app.connect(host) } }
        LaunchedEffect(hostsLoaded, sessionTarget) {
            if (!hostsLoaded) return@LaunchedEffect
            val target = sessionTarget
            if (target != null) {
                sessionTarget = null
                val host = hosts.firstOrNull { it.key == target.hostKey }
                if (host == null) {
                    onError("此通知对应的主机已移除，请重新配对。")
                } else {
                    app.connect(host)
                    selectionHost = host.key
                    detailId = target.sessionId
                    resolvedTarget = false
                    navigate(HomePage.Conversation)
                }
            } else if (endpoint.state.value.hostKey == null && page != HomePage.Hosts && pairingLink == null) {
                hosts.firstOrNull { it.key == app.selectedHostKey }?.let(app::connect)
            }
        }

        val selectedSessionLoaded = detailId != null && detailId in state.sessions
        LaunchedEffect(hostKey, connection.phase, selectionHost, resolvedTarget, selectedSessionLoaded) {
            if (hostKey == null || connection.phase != ConnectionPhase.CONNECTED) return@LaunchedEffect
            if (selectionHost == hostKey && resolvedTarget) {
                // A full resync can omit the selected session from a compact snapshot.
                val id = detailId ?: return@LaunchedEffect
                if (id in endpoint.state.value.sessionState.sessions) return@LaunchedEffect
                remoteAction(onError) {
                    if (endpoint.findSession(id, hostKey) == null) newSession(draftWorkspace)
                }
                return@LaunchedEffect
            }

            restoring = true
            try {
                val saved = detailId.takeIf { selectionHost == hostKey } ?: app.lastSession(hostKey)
                var remembered: Session? = null
                if (saved != null) remoteAction(onError) { remembered = endpoint.findSession(saved, hostKey) }
                val current = endpoint.state.value.sessionState
                val pending = current.pendingSessionIds
                val selected = remembered ?: current.sessions.values.minWithOrNull(drawerSessionOrder(pending))
                selectionHost = hostKey
                detailId = selected?.id
                resolvedTarget = true
                draftWorkspace = null
                selected?.let { app.rememberSession(hostKey, it.id) }
            } finally {
                restoring = false
            }
        }

        val showPicker = page == HomePage.Hosts || pairingLink != null || hostKey == null
        val currentDetail = detailId?.takeIf { selectionHost == hostKey && resolvedTarget }
        BackHandler(enabled = hostKey != null && (showPicker || page != HomePage.Conversation || drawer.isOpen)) {
            when {
                drawer.isOpen -> scope.launch { drawer.close() }
                showPicker -> { pairingLink = null; page = HomePage.Conversation }
                else -> page = HomePage.Conversation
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
        ) { padding ->
            BoxWithConstraints(Modifier.fillMaxSize().padding(padding).consumeWindowInsets(padding)) {
                val drawerWidth = minOf(318.dp, maxWidth * 0.90f)
                when {
                    showPicker -> HostPicker(
                        endpoint = endpoint,
                        hosts = hosts,
                        statuses = statuses,
                        ready = hostsLoaded,
                        storageError = storageError,
                        initialPairing = pairingLink,
                        onPairingRead = { page = HomePage.Hosts; pairingLink = null },
                        onConnect = { host -> app.connect(host); page = HomePage.Conversation },
                        onError = onError,
                        onBack = if (hostKey != null) ({ pairingLink = null; page = HomePage.Conversation }) else null,
                    )
                    page == HomePage.Status -> Column(Modifier.fillMaxSize()) {
                        SecondaryHeader("主机状态与额度") { page = HomePage.Conversation }
                        HostStatusScreen(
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
                            onPickHost = { navigate(HomePage.Hosts) },
                            onError = onError,
                            onReconnect = onReconnect,
                        )
                    }
                    page == HomePage.Settings -> Column(Modifier.fillMaxSize()) {
                        SecondaryHeader("设置") { page = HomePage.Conversation }
                        SettingsScreen(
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
                    else -> {
                        val workspace = state.sessions[currentDetail]?.workspaceId
                        val onMenu = { scope.launch { drawer.open() }; Unit }
                        val otherPending = (state.pendingSessionIds - currentDetail).size
                        ModalNavigationDrawer(
                            drawerState = drawer,
                            drawerContent = {
                                ModalDrawerSheet(
                                    drawerState = drawer,
                                    modifier = Modifier.width(drawerWidth),
                                    drawerContainerColor = TetherPalette.sidebarBg,
                                    windowInsets = WindowInsets(0, 0, 0, 0),
                                ) {
                                    key(hostKey) {
                                        SessionDrawer(
                                            connection = connection,
                                            endpoint = endpoint,
                                            visible = drawer.currentValue == DrawerValue.Open || drawer.targetValue == DrawerValue.Open,
                                            currentSessionId = currentDetail,
                                            currentWorkspaceId = workspace ?: draftWorkspace,
                                            initialExpansion = { app.drawerExpansion(hostKey) },
                                            onExpansionChanged = { app.setDrawerExpansion(hostKey, it) },
                                            onOpenSession = { openSession(hostKey, it) },
                                            onNewSession = { newSession(it) },
                                            onPickHost = { navigate(HomePage.Hosts) },
                                            onStatus = { navigate(HomePage.Status) },
                                            onSettings = { navigate(HomePage.Settings) },
                                        )
                                    }
                                }
                            },
                        ) {
                            when {
                                restoring || (connection.phase == ConnectionPhase.CONNECTED &&
                                    (selectionHost != hostKey || !resolvedTarget)) -> Column(Modifier.fillMaxSize()) {
                                    ConversationHeader("会话", onMenu = onMenu, pendingCount = otherPending)
                                    Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                                        CircularProgressIndicator()
                                    }
                                }
                                currentDetail != null -> savedContent.SaveableStateProvider("conversation:$hostKey:$currentDetail") {
                                    SessionDetail(
                                        sessionId = currentDetail,
                                        endpoint = endpoint,
                                        onMenu = onMenu,
                                        onNewSession = { newSession(workspace) },
                                        onDeleted = { newSession(workspace) },
                                        onOpenSession = { openSession(hostKey, it) },
                                        onRetry = onReconnect,
                                        onError = onError,
                                    )
                                }
                                else -> savedContent.SaveableStateProvider("draft:$hostKey") {
                                    key(draftVersion) {
                                        NewSessionHome(
                                            endpoint = endpoint,
                                            initialWorkspaceId = draftWorkspace,
                                            onMenu = onMenu,
                                            onPending = { openSession(hostKey, it) },
                                            onCreated = { openSession(hostKey, it) },
                                            onRetry = onReconnect,
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

private enum class HomePage { Conversation, Hosts, Status, Settings }

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SecondaryHeader(title: String, onBack: () -> Unit) {
    TopAppBar(
        title = { Text(title, style = MaterialTheme.typography.titleLarge) },
        navigationIcon = {
            IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "返回会话") }
        },
        colors = TopAppBarDefaults.topAppBarColors(containerColor = TetherPalette.canvasBg),
        windowInsets = WindowInsets(0, 0, 0, 0),
    )
}
