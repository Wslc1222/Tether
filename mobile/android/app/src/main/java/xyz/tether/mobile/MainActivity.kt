package xyz.tether.mobile

import android.Manifest
import android.content.Context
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
import androidx.compose.foundation.layout.Row
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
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
import androidx.compose.material3.DrawerState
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
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val conversations by lazy { ViewModelProvider(this)[ConversationStore::class.java] }
    private val app by lazy { (application as TetherApplication).container }
    private var pairingLink by mutableStateOf<String?>(null)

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

    override fun onStart() {
        super.onStart()
        app.endpoint.foreground(true)
    }

    override fun onStop() {
        app.endpoint.foreground(false)
        super.onStop()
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
                conversations.sessionTarget = null
                pairingLink = uri.toString()
            }
            SessionNotifications.OPEN_SESSION -> if (uri.host == "session") {
                val host = uri.getQueryParameter("host")?.takeIf(String::isNotBlank) ?: return
                val session = uri.getQueryParameter("id")?.takeIf(String::isNotBlank) ?: return
                pairingLink = null
                conversations.sessionTarget = SessionTarget(host, session)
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
        val snackbars = conversations.snackbars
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
        val warning = statuses[hostKey]?.warning
        LaunchedEffect(hostKey, warning) { warning?.let(onError) }
        var restoring by remember(hostKey) { mutableStateOf(false) }
        var restoreError by remember(hostKey) { mutableStateOf<String?>(null) }
        var restoreAttempt by remember(hostKey) { mutableStateOf(0) }
        val state = connection.sessionState

        val plugins = remember(hostKey) { conversations.plugins(endpoint, hostKey, applicationContext) }
        DisposableEffect(plugins) {
            onDispose {
                if (!isChangingConfigurations) plugins.reconcile(endpoint.state.value, null)
            }
        }
        val forms = plugins.dialogs.bind(connection)
        val pane = remember(hostKey, detailId) {
            if (hostKey != null && detailId != null) conversations.session(hostKey, detailId).pane
            else plugins.windows.commandPane
        }
        plugins.windows.pane = pane
        var sessionsVisible by rememberSaveable(hostKey) { mutableStateOf(true) }

        fun openSession(key: String, id: String) {
            pane.clear()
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
            pane.clear()
            if (hostKey != null) conversations.forget(hostKey, null)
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
            if (destination != HomePage.Conversation) pane.clear()
            page = destination
            scope.launch { drawer.close() }
        }

        val onReconnect = hosts.firstOrNull { it.key == hostKey }?.let { host -> { app.connect(host) } }
        LaunchedEffect(hostsLoaded, conversations.sessionTarget) {
            if (!hostsLoaded) return@LaunchedEffect
            val target = conversations.sessionTarget
            if (target != null) {
                conversations.sessionTarget = null
                val host = hosts.firstOrNull { it.key == target.hostKey.stableHostId() }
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
                val window = windowClassForWidth(maxWidth)
                val activePlugin = state.plugins.find { it.enabled && it.id == plugins.active }
                val conversation = page == HomePage.Conversation && !showPicker
                val expanded = window == TetherWindowClass.Expanded
                val pluginLayout = plugins.windows.layout(maxWidth, state.plugins, sessionsVisible)
                val layout = pluginLayout.panes
                val palette = TetherPalette
                val theme = remember(palette) { palette.webTheme() }
                SideEffect { plugins.reconcile(connection, pluginLayout.takeIf { conversation }, theme) }
                val inspecting = expanded && conversation && activePlugin == null && pluginLayout.at(SlotPlace.Tab) == null && currentDetail != null &&
                    pane.target == SupportingPaneTarget.SessionInspector(currentDetail)
                val drawerAvailable = !expanded || (activePlugin != null && activePlugin.sidebarMode != "sessions")
                val right = pluginLayout.at(SlotPlace.Right)
                val left = pluginLayout.at(SlotPlace.Left)
                val tab = pluginLayout.at(SlotPlace.Tab)
                val back = homeBackAction(
                    page, showPicker, drawerActive && drawerAvailable, activePlugin != null, inspecting,
                    panelOpen = right != null, tabOpen = tab != null, sidebarOpen = left != null,
                )
                // Dialog、DropdownMenu 和 ModalBottomSheet 在自己的窗口先消费返回。
                BackHandler(enabled = hostKey != null && back != HomeBack.Exit) {
                    when (back) {
                        HomeBack.Picker -> exitPicker()
                        HomeBack.Inspector -> pane.close()
                        HomeBack.PluginPanel -> right?.let(plugins.windows::close)
                        HomeBack.PluginSidebar -> left?.let(plugins.windows::close)
                        HomeBack.Tab -> plugins.windows.collapseTab()
                        HomeBack.Drawer -> scope.launch { drawer.close() }
                        HomeBack.Plugin -> plugins.leave()
                        HomeBack.Secondary -> page = HomePage.Conversation
                        HomeBack.Exit -> Unit
                    }
                }
                val drawerWidth = minOf(320.dp, (maxWidth - layout.railWidth) * 0.90f)
                LaunchedEffect(drawerAvailable, conversation) {
                    if (!drawerAvailable || !conversation) drawer.snapTo(DrawerValue.Closed)
                }
                CompositionLocalProvider(LocalWindowClass provides window) {
                    Row(Modifier.fillMaxSize()) {
                        if (!showPicker) {
                            TetherNavigationRail(
                                page = page,
                                plugins = state.plugins,
                                activePluginId = right?.id?.takeIf { id -> state.plugins.any { it.id == id && it.rail != null } } ?: activePlugin?.id,
                                pendingCount = state.pendingCount,
                                pluginsEnabled = connection.phase == ConnectionPhase.CONNECTED,
                                onNavigate = {
                                    if (it == HomePage.Conversation) plugins.leave()
                                    navigate(it)
                                },
                                onPlugin = {
                                    navigate(HomePage.Conversation)
                                    plugins.open(it, expanded)
                                },
                            )
                        }
                        Box(Modifier.weight(1f).fillMaxSize()) {
                            when {
                                showPicker -> HostPicker(
                                    endpoint = endpoint,
                                    hosts = hosts,
                                    statuses = statuses,
                                    ready = hostsLoaded,
                                    storageError = storageError,
                                    initialPairing = pairingLink,
                                    onPairingRead = { page = page.openHostPicker(); pairingLink = null },
                                    onConnect = { host ->
                                        pane.clear()
                                        app.connect(host)
                                        page = HomePage.Conversation
                                    },
                                    onError = onError,
                                    onBack = if (hostKey != null) exitPicker else null,
                                )
                                page == HomePage.Status -> Column(Modifier.fillMaxSize()) {
                                    SecondaryHeader(
                                        title = "主机状态与额度",
                                        onPickHost = { navigate(page.openHostPicker()) },
                                    ) { page = HomePage.Conversation }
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
                                        onError = onError,
                                        onReconnect = onReconnect,
                                        onOpenSettings = { navigate(HomePage.Settings) },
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
                                    val onMenu: () -> Unit = {
                                        when {
                                            drawerAvailable -> scope.launch { drawer.open() }
                                            layout.dockedLeft == LeftPane.None && (inspecting || right != null) -> {
                                                if (right != null) plugins.windows.close(right) else pane.close()
                                                sessionsVisible = true
                                            }
                                            else -> sessionsVisible = !sessionsVisible
                                        }
                                    }
                                    val otherPending = (state.pendingSessionIds - currentDetail).size
                                    val contextWorkspace = when {
                                        activePlugin != null -> activePlugin.viewContext?.workspaceId
                                        currentDetail != null -> workspace
                                        else -> draftWorkspace ?: state.workspaces.firstOrNull()?.id
                                    }
                                    val contextSession = if (activePlugin != null) activePlugin.viewContext?.sessionId else currentDetail
                                    val pluginActions = PluginActions(activePlugin, buildSet {
                                        if (contextWorkspace != null) add("workspace")
                                        if (currentDetail != null && currentDetail in state.sessions) add("session")
                                        if (state.runners.any(RunnerInfo::available)) add("runners")
                                    })
                                    plugins.Surfaces(connection, contextWorkspace, contextSession, forms, pluginLayout) { target ->
                                        plugins.leave()
                                        navigate(if (target == PluginDestination.Settings) HomePage.Settings else HomePage.Conversation)
                                        when (target) {
                                            PluginDestination.Settings -> Unit
                                            is PluginDestination.MainView -> {
                                                val plugin = state.plugins.find { it.id == target.pluginId && it.enabled && "main_view" in it.slots }
                                                if (plugin == null) onError("目标插件主视图不可用")
                                                else plugins.windows.openMain(plugin, expanded)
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
                                    val docked = layout.dockedLeft == LeftPane.Sessions
                                    val showList = docked || (drawerAvailable && drawerActive)
                                    LaunchedEffect(showList, hostKey, connection.phase) {
                                        if (showList && state.plugins.isNotEmpty() && connection.phase == ConnectionPhase.CONNECTED)
                                            plugins.runRpc { endpoint.refreshPlugins(hostKey) }
                                    }
                                    val sessionList: @Composable () -> Unit = {
                                        key(hostKey) {
                                            SessionListPane(
                                                connection = connection,
                                                endpoint = endpoint,
                                                visible = showList,
                                                pluginActions = pluginActions,
                                                sessionTags = { plugins.StatusItems(state.plugins, it) },
                                                onPlugin = {
                                                    plugins.open(it, expanded)
                                                    scope.launch { drawer.close() }
                                                },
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
                                    ConversationFrame(plugins, connection, pluginLayout, drawer, drawerWidth, drawerAvailable, sessionList) {
                                        if (activePlugin == null) plugins.CommandTabs(state.plugins)
                                        when {
                                            activePlugin != null -> plugins.PluginHostScreen(activePlugin, connection, pluginActions, pluginLayout, onMenu)
                                            tab != null -> plugins.Panel(connection, pluginLayout, tab, Modifier.fillMaxSize())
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
                                                DisposableEffect(hostKey, currentDetail) {
                                                    onDispose {
                                                        if (!isChangingConfigurations) endpoint.closeTimeline(currentDetail, hostKey)
                                                    }
                                                }
                                                SessionDetail(
                                                    ui = conversations.session(hostKey, currentDetail),
                                                    layout = layout,
                                                    pane = pane,
                                                    sessionId = currentDetail,
                                                    pluginFooter = { plugins.StatusItems(state.plugins) },
                                                    pluginActions = { plugins.HeaderActions(state.plugins, pluginActions) },
                                                    endpoint = endpoint,
                                                    onMenu = onMenu,
                                                    onNewSession = { newSession(workspace) },
                                                    onDeleted = {
                                                        conversations.forget(hostKey, currentDetail)
                                                        newSession(workspace)
                                                    },
                                                    onOpenSession = { openSession(hostKey, it) },
                                                    onRetry = onReconnect,
                                                    onError = onError,
                                                )
                                            }
                                            else -> savedContent.SaveableStateProvider("draft:$hostKey") {
                                                key(draftVersion) {
                                                    NewSessionHome(
                                                        ui = conversations.session(hostKey, null),
                                                        endpoint = endpoint,
                                                        initialWorkspaceId = draftWorkspace,
                                                        onWorkspaceSelected = { draftWorkspace = it },
                                                        onMenu = onMenu,
                                                        onPending = { openSession(hostKey, it) },
                                                        onCreated = {
                                                            conversations.forget(hostKey, null)
                                                            openSession(hostKey, it)
                                                        },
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
    }
}

// 只切换列表的挂载位置。正文始终处在同一个组合位置，避免断点变化触发时间线清理。
@Composable
private fun ConversationFrame(
    plugins: MobilePlugins,
    connection: EndpointState,
    pluginLayout: PluginLayout,
    drawer: DrawerState,
    drawerWidth: Dp,
    drawerAvailable: Boolean,
    sessionList: @Composable () -> Unit,
    content: @Composable () -> Unit,
) {
    val layout = pluginLayout.panes
    ModalNavigationDrawer(
        drawerState = drawer,
        gesturesEnabled = drawerAvailable,
        drawerContent = {
            ModalDrawerSheet(
                modifier = Modifier.width(drawerWidth),
                drawerContainerColor = TetherPalette.sidebarBg,
                windowInsets = WindowInsets(0),
            ) {
                if (drawerAvailable) sessionList()
            }
        },
    ) {
        Row(Modifier.fillMaxSize()) {
            if (layout.dockedLeft == LeftPane.Sessions) Box(Modifier.width(layout.leftWidth)) { sessionList() }
            pluginLayout.at(SlotPlace.Left)?.let {
                plugins.Panel(connection, pluginLayout, it, Modifier.width(layout.leftWidth).fillMaxSize())
            }
            Column(Modifier.weight(1f).fillMaxSize()) { content() }
            pluginLayout.at(SlotPlace.Right)?.let {
                plugins.Panel(connection, pluginLayout, it, Modifier.width(layout.rightWidth).fillMaxSize())
            }
        }
    }
}

// ViewModel 只保存在内存，旋转时沿用同一组草稿、上传缓存和提交任务。
internal class ConversationStore : ViewModel() {
    val snackbars = SnackbarHostState()
    private var pluginHost: MobilePlugins? = null

    fun plugins(endpoint: RelayMacEndpoint, host: String?, application: Context): MobilePlugins {
        pluginHost?.takeIf { it.host == host }?.let { return it }
        return MobilePlugins(endpoint, host, viewModelScope, application) { message ->
            viewModelScope.launch { snackbars.showSnackbar(message) }
        }.also { pluginHost = it }
    }

    var sessionTarget by mutableStateOf<SessionTarget?>(null)
    private val sessions = mutableMapOf<Pair<String, String?>, ConversationState>()

    fun session(host: String, id: String?): ConversationState =
        sessions.getOrPut(host to id) { ConversationState(host, viewModelScope) }

    fun forget(host: String, id: String?) {
        sessions.remove(host to id)
    }
}

internal enum class HomeBack { Picker, Inspector, PluginPanel, Drawer, PluginSidebar, Tab, Plugin, Secondary, Exit }

internal fun homeBackAction(
    page: HomePage,
    showPicker: Boolean,
    drawerActive: Boolean,
    pluginActive: Boolean,
    inspectorOpen: Boolean,
    panelOpen: Boolean = false,
    tabOpen: Boolean = false,
    sidebarOpen: Boolean = false,
): HomeBack = when {
    showPicker -> HomeBack.Picker
    page != HomePage.Conversation -> HomeBack.Secondary
    inspectorOpen && !tabOpen -> HomeBack.Inspector
    drawerActive -> HomeBack.Drawer
    panelOpen -> HomeBack.PluginPanel
    sidebarOpen -> HomeBack.PluginSidebar
    tabOpen -> HomeBack.Tab
    pluginActive -> HomeBack.Plugin
    else -> HomeBack.Exit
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
private fun SecondaryHeader(title: String, onPickHost: (() -> Unit)? = null, onBack: () -> Unit) {
    TopAppBar(
        title = { Text(title, style = MaterialTheme.typography.titleMedium) },
        actions = {
            if (onPickHost != null) TextButton(onClick = onPickHost) {
                Text("切换主机", style = MaterialTheme.typography.labelLarge, color = TetherPalette.accent)
            }
        },
        navigationIcon = {
            IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "返回会话") }
        },
        colors = TopAppBarDefaults.topAppBarColors(containerColor = TetherPalette.canvasBg),
        windowInsets = WindowInsets(0, 0, 0, 0),
    )
}
