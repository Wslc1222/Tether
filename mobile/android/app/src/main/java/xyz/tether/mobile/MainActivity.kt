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
import androidx.compose.material3.TextButton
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
        val hostKey = connection.hostKey
        var restoring by remember(hostKey) { mutableStateOf(false) }
        var restoreError by remember(hostKey) { mutableStateOf<String?>(null) }
        var restoreAttempt by remember(hostKey) { mutableStateOf(0) }
        val state = connection.sessionState

        val plugins = remember(hostKey) { MobilePlugins(endpoint, hostKey, scope, onError) }
        val forms = plugins.dialogs.bind(connection)

        fun openSession(key: String, id: String) {
            plugins.leave()
            selectionHost = key
            detailId = id
            resolvedTarget = true
            restoreError = null
            page = HomePage.Conversation
            app.rememberSession(key, id)
            scope.launch { drawer.close() }
        }

        fun newSession(workspaceId: String?) {
            plugins.leave()
            selectionHost = hostKey
            detailId = null
            resolvedTarget = true
            restoreError = null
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
                    plugins.leave()
                    app.connect(host)
                    selectionHost = host.key
                    detailId = target.sessionId
                    resolvedTarget = false
                    navigate(HomePage.Conversation)
                }
            } else if (endpoint.state.value.hostKey == null && !page.isHostPicker && pairingLink == null) {
                hosts.firstOrNull { it.key == app.selectedHostKey }?.let(app::connect)
            }
        }

        val selectedSessionLoaded = detailId != null && detailId in state.sessions
        LaunchedEffect(
            hostKey, connection.phase, selectionHost, detailId, resolvedTarget,
            selectedSessionLoaded, state.snapshotGeneration, restoreAttempt,
        ) {
            if (hostKey == null || connection.phase != ConnectionPhase.CONNECTED) return@LaunchedEffect
            val sameHost = selectionHost == hostKey
            if (sameHost && resolvedTarget && (detailId == null || selectedSessionLoaded)) return@LaunchedEffect

            restoring = true
            restoreError = null
            try {
                remoteAction({ restoreError = it }) {
                    val saved = detailId.takeIf { sameHost } ?: app.lastSession(hostKey)
                    val selected = resolveHomeSession(
                        state = endpoint.state.value.sessionState,
                        rememberedId = saved,
                        find = { endpoint.findSession(it, hostKey) },
                        newest = { endpoint.newestSession(hostKey) },
                    )
                    selectionHost = hostKey
                    detailId = selected?.id
                    resolvedTarget = true
                    draftWorkspace = null
                    app.rememberSession(hostKey, selected?.id)
                }
            } finally {
                restoring = false
            }
        }

        val showPicker = page.isHostPicker || pairingLink != null || hostKey == null
        val currentDetail = detailId?.takeIf { selectionHost == hostKey && resolvedTarget }
        val drawerActive = drawerConsumesBack(drawer.currentValue, drawer.targetValue)
        val exitPicker = { pairingLink = null; page = page.backFromHostPicker() }
        BackHandler(enabled = hostKey != null && (showPicker || page != HomePage.Conversation || drawerActive)) {
            when {
                drawerActive -> scope.launch { drawer.close() }
                showPicker -> exitPicker()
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
                        onPairingRead = { page = page.openHostPicker(); pairingLink = null },
                        onConnect = { host -> app.connect(host); page = HomePage.Conversation },
                        onError = onError,
                        onBack = if (hostKey != null) exitPicker else null,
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
                            onPickHost = { navigate(page.openHostPicker()) },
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
                        val activePlugin = state.plugins.find { it.enabled && it.id == plugins.active }
                        val contextWorkspace = if (currentDetail != null) workspace
                            else draftWorkspace ?: state.workspaces.firstOrNull()?.id
                        val pluginActions = PluginActions(activePlugin, buildSet {
                            if (contextWorkspace != null) add("workspace")
                            if (currentDetail != null && currentDetail in state.sessions) add("session")
                            if (state.runners.any(RunnerInfo::available)) add("runners")
                        })
                        plugins.Surfaces(connection, contextWorkspace, currentDetail, forms) { target ->
                            plugins.leave()
                            navigate(if (target == PluginDestination.Settings) HomePage.Settings else HomePage.Conversation)
                            when (target) {
                                PluginDestination.Settings -> Unit
                                is PluginDestination.MainView -> {
                                    if (state.plugins.any { it.id == target.pluginId && it.enabled && "main_view" in it.slots })
                                        plugins.active = target.pluginId
                                    else onError("目标插件主视图不可用")
                                }
                                is PluginDestination.Command -> target.sessionId?.let { id ->
                                    plugins.runRpc {
                                        val session = endpoint.findSession(id,hostKey)
                                        if (session == null) onError("目标会话不存在")
                                        else openSession(hostKey,session.id)
                                    }
                                }
                            }
                        }
                        LaunchedEffect(drawerActive, hostKey) {
                            if (drawerActive && state.plugins.isNotEmpty() && connection.phase == ConnectionPhase.CONNECTED)
                                plugins.runRpc { endpoint.refreshPlugins(hostKey) }
                        }
                        BackHandler(activePlugin != null && !drawerActive) { plugins.leave() }
                        ModalNavigationDrawer(
                            drawerState = drawer,
                            gesturesEnabled = drawer.isOpen,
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
                                            visible = drawerActive,
                                            sessionTags = { plugins.StatusItems(state.plugins,it) },
                                            pluginActions = pluginActions,
                                            onPlugin = { plugins.open(it); scope.launch { drawer.close() } },
                                            currentSessionId = currentDetail,
                                            currentWorkspaceId = workspace ?: draftWorkspace,
                                            initialExpansion = { app.drawerExpansion(hostKey) },
                                            onExpansionChanged = { app.setDrawerExpansion(hostKey, it) },
                                            onOpenSession = { openSession(hostKey, it) },
                                            onNewSession = { newSession(it) },
                                            onPickHost = { navigate(page.openHostPicker()) },
                                            onStatus = { navigate(HomePage.Status) },
                                            onSettings = { navigate(HomePage.Settings) },
                                        )
                                    }
                                }
                            },
                        ) {
                            Column(Modifier.fillMaxSize()) {
                                if (activePlugin == null) plugins.CommandTabs(state.plugins)
                                when {
                                    activePlugin != null -> plugins.PluginHostScreen(activePlugin, connection, pluginActions, onMenu)
                                    restoring || restoreError != null || (connection.phase == ConnectionPhase.CONNECTED &&
                                        (selectionHost != hostKey || !resolvedTarget)) -> Column(Modifier.fillMaxSize()) {
                                        ConversationHeader("会话", onMenu = onMenu, pendingCount = otherPending)
                                        ConnectionBanner(connection, onReconnect)
                                        Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                                            val error = restoreError
                                            if (error == null) CircularProgressIndicator()
                                            else Column(
                                                Modifier.padding(20.dp),
                                                horizontalAlignment = Alignment.CenterHorizontally,
                                            ) {
                                                Text(error, color = TetherPalette.textSecondary, style = MaterialTheme.typography.bodyMedium)
                                                TextButton(
                                                    enabled = connection.phase == ConnectionPhase.CONNECTED,
                                                    onClick = { restoreAttempt++ },
                                                ) { Text("重试打开会话") }
                                            }
                                        }
                                    }
                                    currentDetail != null -> savedContent.SaveableStateProvider("conversation:$hostKey:$currentDetail") {
                                        SessionDetail(
                                            sessionId = currentDetail,
                                            pluginFooter = { plugins.StatusItems(state.plugins) },
                                            pluginActions = { plugins.HeaderActions(state.plugins, pluginActions) },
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
                                                onWorkspaceSelected = { draftWorkspace = it },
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
}

internal enum class HomePage {
    Conversation, Hosts, HostsFromStatus, Status, Settings;

    val isHostPicker: Boolean get() = this == Hosts || this == HostsFromStatus

    fun openHostPicker(): HomePage = if (this == Status || this == HostsFromStatus) HostsFromStatus else Hosts

    fun backFromHostPicker(): HomePage = if (this == Status || this == HostsFromStatus) Status else Conversation
}

internal fun drawerConsumesBack(current: DrawerValue, target: DrawerValue): Boolean =
    current == DrawerValue.Open || target == DrawerValue.Open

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
