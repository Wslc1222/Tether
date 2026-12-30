@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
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
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val conversations by lazy { ViewModelProvider(this)[ConversationStore::class.java] }
    private val app by lazy { (application as TetherApplication).container }
    private var pairingLink: String?
        get() = conversations.pairingLink
        set(value) { conversations.pairingLink = value }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        app.updater.startup(app.settings.value.autoCheckUpdates)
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

    override fun onResume() {
        super.onResume()
        app.updater.resume()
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
        var picker by rememberSaveable { mutableStateOf(false) }
        var drawer by remember(connection.hostKey) { mutableStateOf(false) }
        var origin by rememberSaveable { mutableStateOf(PluginOrigin.SessionAction) }
        var quick by remember(connection.hostKey) { mutableStateOf<String?>(null) }
        var filter by remember(connection.hostKey) { mutableStateOf(InboxFilter()) }
        val onError: (String) -> Unit = { message -> scope.launch { snackbars.showSnackbar(message) } }
        var page by rememberSaveable { mutableStateOf<TopTab>(TopTab.Chat) }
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
            page = TopTab.Chat
            quick = null
            app.rememberSession(key, id)
            drawer = false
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
            page = TopTab.Chat
            drawer = false
        }

        fun navigate(destination: TopTab) {
            plugins.leave()
            picker = false
            drawer = false
            quick = null
            page = destination
        }

        val onReconnect = hosts.firstOrNull { it.key == hostKey }?.let { host -> { app.connect(host, force = true) } }
        LaunchedEffect(hostsLoaded, conversations.sessionTarget) {
            if (!hostsLoaded) return@LaunchedEffect
            val target = conversations.sessionTarget
            if (target != null) {
                conversations.sessionTarget = null
                val host = hosts.firstOrNull { it.key == target.hostKey.stableHostId() }
                if (host == null) {
                    onError("此通知对应的主机已移除，请重新配对。")
                } else {
                    app.connect(host, force = false)
                    selectionHost = host.key
                    detailId = target.sessionId
                    resolvedTarget = false
                    navigate(TopTab.Chat)
                }
            } else if (endpoint.state.value.hostKey == null && !picker && pairingLink == null) {
                hosts.firstOrNull { it.key == app.selectedHostKey }?.let { app.connect(it, force = false) }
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

        val showPicker = picker || pairingLink != null || hostKey == null
        val currentDetail = detailId?.takeIf { selectionHost == hostKey && resolvedTarget }
        val exitPicker = { pairingLink = null; picker = false }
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
            contentWindowInsets = WindowInsets.safeDrawing,
            snackbarHost = { SnackbarHost(snackbars) },
        ) { padding ->
            BoxWithConstraints(Modifier.fillMaxSize().padding(padding).consumeWindowInsets(padding)) {
                val window = windowClassForWidth(maxWidth)
                if (showPicker) {
                    BackHandler(hostKey != null) { exitPicker() }
                    SideEffect { plugins.reconcile(connection, null) }
                    HostPicker(
                        endpoint = endpoint,
                        hosts = hosts,
                        statuses = statuses,
                        ready = hostsLoaded,
                        storageError = storageError,
                        initialPairing = pairingLink,
                        onPairingRead = { picker = true; pairingLink = null },
                        onConnect = { host ->
                            pane.clear()
                            app.connect(host, force = false)
                            navigate(TopTab.Chat)
                        },
                        onError = onError,
                        onBack = if (hostKey != null) exitPicker else null,
                    )
                    return@BoxWithConstraints
                }

                val drawerWidth = minOf(340.dp, (maxWidth - window.railWidth) * .86f)
                val compact = window == TetherWindowClass.Compact
                val fitsPluginSidebar = maxWidth - window.railWidth >= MIN_MAIN_PANE_WIDTH + 264.dp
                val expanded = window == TetherWindowClass.Expanded
                val connected = connection.phase == ConnectionPhase.CONNECTED
                val activePlugin = state.plugins.find { it.enabled && it.id == plugins.active && "main_view" in it.slots }
                var savedPins by remember(hostKey) { mutableStateOf(app.pins(hostKey)) }
                val pins = resolvedPins(savedPins, state.plugins).orEmpty()
                val pinned = pins.mapNotNull { id -> state.plugins.find { it.id == id } }
                fun persist(ids: List<String>) {
                    savedPins = ids
                    app.savePins(hostKey, ids)
                    if ((page as? TopTab.PinnedPlugin)?.id?.let { it !in ids } == true) navigate(TopTab.Plugins)
                }
                LaunchedEffect(hostKey, connected, pins, savedPins) {
                    if (connected && savedPins == null && pins.isNotEmpty()) persist(pins)
                }
                val workspace = state.sessions[currentDetail]?.workspaceId
                val contextWorkspace = if (activePlugin != null) activePlugin.viewContext?.workspaceId
                    else workspace ?: draftWorkspace ?: state.workspaces.firstOrNull()?.id
                val contextSession = if (activePlugin != null) activePlugin.viewContext?.sessionId else currentDetail
                val pluginActions = PluginActions(activePlugin, buildSet {
                    if (contextWorkspace != null) add("workspace")
                    if (currentDetail in state.sessions) add("session")
                    if (state.runners.any(RunnerInfo::available)) add("runners")
                })
                val actionsSheet: @Composable (() -> Unit) -> Unit = { close ->
                    state.plugins.forEach { p ->
                        pluginActions.headers(p).forEach { h ->
                            SheetOption(h.str("label").ifBlank { p.name }, h.str("icon").ifBlank { p.icon ?: "blocks" },
                                detail = p.name.takeIf { it != h.str("label") }, enabled = connected) {
                                close()
                                origin = PluginOrigin.SessionAction
                                plugins.header(p, h)
                            }
                        }
                    }
                }
                fun openPlugin(entry: PluginDrawerEntry, source: PluginOrigin) {
                    navigate(if (source == PluginOrigin.Directory) TopTab.Plugins else TopTab.PinnedPlugin(entry.plugin.id))
                    origin = source
                    plugins.open(entry, fitsPluginSidebar)
                }
                val mode = drawerMode(page, activePlugin)
                val pluginLayout = plugins.windows.layout(maxWidth, state.plugins,
                    sessionsVisible && mode in listOf(DrawerMode.Sessions, DrawerMode.Inbox), drawerOpen = drawer)
                val layout = pluginLayout.panes
                val palette = TetherPalette
                val theme = remember(palette) { palette.webTheme() }
                SideEffect { plugins.reconcile(connection, pluginLayout, theme) }
                val right = pluginLayout.at(SlotPlace.Right)
                val left = pluginLayout.at(SlotPlace.Left)
                val stage = pluginLayout.at(SlotPlace.Stage)
                val tab = pluginLayout.at(SlotPlace.Tab)
                val floatingLeft = pluginLayout.at(SlotPlace.Drawer)
                val inspecting = expanded && page == TopTab.Chat && activePlugin == null && tab == null &&
                    currentDetail != null && pane.target == SupportingPaneTarget.SessionInspector(currentDetail)
                val drawerAvailable = (mode != DrawerMode.None || floatingLeft != null) &&
                    layout.dockedLeft == LeftPane.None && stage == null && tab == null
                val drawerActive = drawerAvailable && (drawer || floatingLeft != null)
                LaunchedEffect(drawerAvailable) { if (!drawerAvailable) drawer = false }
                val onMenu: () -> Unit = {
                    when {
                        drawerActive -> {
                            drawer = false
                            plugins.windows.dismissSidebar()
                        }
                        mode == DrawerMode.Plugin && activePlugin != null ->
                            plugins.windows.toggleSidebar(PluginSlot(activePlugin.id, "left_sidebar"), pluginLayout)
                        compact || maxWidth - layout.railWidth < MIN_MAIN_PANE_WIDTH + 296.dp -> drawer = true
                        layout.dockedLeft == LeftPane.None && (inspecting || right != null) -> {
                            if (right != null) plugins.windows.close(right) else pane.close()
                            sessionsVisible = true
                        }
                        else -> sessionsVisible = !sessionsVisible
                    }
                }
                val overlay = forms.isNotEmpty() || pluginLayout.positions.values.any {
                    it == SlotPlace.Modal || it == SlotPlace.Dialog || it == SlotPlace.Sheet
                }
                val back = homeBackAction(page, false, drawerActive, activePlugin != null, inspecting,
                    panelOpen = right != null || stage != null, tabOpen = tab != null, sidebarOpen = left != null, overlayOpen = overlay)
                // 弹窗自身的 onDismissRequest 负责向插件回传结果。
                BackHandler(back != HomeBack.Exit && back != HomeBack.PluginOverlay) {
                    when (back) {
                        HomeBack.Drawer -> onMenu()
                        HomeBack.Inspector -> pane.close()
                        HomeBack.PluginPanel -> (stage ?: right)?.let(plugins.windows::close)
                        HomeBack.PluginSidebar -> plugins.windows.dismissSidebar()
                        HomeBack.Tab -> plugins.windows.collapseTab()
                        HomeBack.Plugin -> navigate(origin.returnTab())
                        HomeBack.Secondary -> navigate(TopTab.Chat)
                        else -> Unit
                    }
                }
                LaunchedEffect(page, activePlugin, connected, pluginLayout.positions) {
                    if (connected && ((plugins.active != null && activePlugin == null) ||
                            (page is TopTab.PinnedPlugin && pluginLayout.positions.isEmpty()))) navigate(origin.returnTab())
                }
                plugins.Surfaces(connection, contextWorkspace, contextSession, forms, drawerActive, pluginLayout) { target ->
                    when (target) {
                        PluginDestination.Hosts -> navigate(TopTab.Hosts)
                        PluginDestination.Plugins -> navigate(TopTab.Plugins)
                        is PluginDestination.MainView -> {
                            val p = state.plugins.find { it.id == target.pluginId && it.enabled && "main_view" in it.slots }
                            if (p == null) onError("目标插件主视图不可用")
                            else {
                                navigate(TopTab.Chat)
                                origin = PluginOrigin.PluginNavigate
                                plugins.windows.openMain(p, fitsPluginSidebar)
                            }
                        }
                        is PluginDestination.Command -> {
                            navigate(TopTab.Chat)
                            target.sessionId?.let { id ->
                                plugins.runRpc {
                                    val session = endpoint.findSession(id, hostKey)
                                    if (session == null) onError("目标会话不存在") else openSession(hostKey, id)
                                }
                            }
                        }
                    }
                }
                quick?.let { id ->
                    if (id !in state.pendingSessionIds) LaunchedEffect(id) { quick = null }
                    else TetherSheet(if (id in state.approvals) "快速审批" else "快速回答", { quick = null }) {
                        val target = state.sessions[id]
                        Text(listOfNotNull(state.workspaces.find { it.id == target?.workspaceId }?.name,
                            target?.title ?: "待处理").joinToString(" · "),
                            style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
                        val ui = conversations.session(hostKey, id)
                        PendingControls(ui, connection, endpoint, id)
                        ui.failure?.let { Text(it, color = palette.errorText) }
                    }
                }
                val otherPending = (state.pendingSessionIds - currentDetail).size
                val drawerContent: @Composable () -> Unit = {
                    when {
                        floatingLeft != null -> plugins.Panel(connection, pluginLayout, floatingLeft, Modifier.fillMaxSize())
                        // 预览阶段不挂载插件，手势确认后由统一布局接管 left_sidebar。
                        mode == DrawerMode.Plugin && activePlugin != null -> Column(
                            Modifier.fillMaxWidth().padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Text(activePlugin.name.ifBlank { activePlugin.id }, style = MaterialTheme.typography.titleMedium)
                            LinearProgressIndicator(Modifier.fillMaxWidth())
                            Text("插件侧栏", style = MaterialTheme.typography.bodySmall, color = palette.textSecondary)
                        }
                        mode == DrawerMode.Inbox -> InboxDrawer(state, filter, { filter = it }) { endpoint.clearCompletions(hostKey) }
                        mode == DrawerMode.Sessions -> key(hostKey) {
                            SessionListPane(connection, endpoint, visible = true,
                                sessionTags = { plugins.StatusItems(state.plugins, it) },
                                currentSessionId = currentDetail, currentWorkspaceId = workspace ?: draftWorkspace,
                                initialExpansion = { app.drawerExpansion(hostKey) },
                                onExpansionChanged = { app.setDrawerExpansion(hostKey, it) },
                                onOpenSession = { openSession(hostKey, it) }, onNewSession = { newSession(it) }, onError = onError)
                        }
                        else -> Unit
                    }
                }
                val imeVisible = WindowInsets.ime.getBottom(LocalDensity.current) > 0
                var readingCollapsed by remember(hostKey, page, currentDetail, activePlugin?.id, stage, tab) { mutableStateOf(false) }
                val showDock = compact && !imeVisible
                val dockInset by animateDpAsState(
                    targetValue = when {
                        !showDock -> 0.dp
                        readingCollapsed -> DockHandleHeight
                        else -> FloatingDockHeight
                    },
                    animationSpec = tween(180),
                    label = "浮空底栏避让",
                )
                val selected = when {
                    page is TopTab.PinnedPlugin -> page
                    activePlugin != null -> TopTab.Plugins
                    else -> page
                }
                val main: @Composable () -> Unit = {
                    if (activePlugin == null && page == TopTab.Chat && stage == null) plugins.CommandTabs(state.plugins)
                    when {
                        stage != null -> plugins.Panel(connection, pluginLayout, stage, Modifier.fillMaxSize())
                        tab != null -> plugins.Panel(connection, pluginLayout, tab, Modifier.fillMaxSize())
                        activePlugin != null -> plugins.PluginHostScreen(activePlugin, connection, pluginActions,
                            pluginLayout, onMenu.takeUnless { mode == DrawerMode.None })
                        page == TopTab.Inbox -> InboxScreen(connection, endpoint, conversations, filter,
                            { filter = InboxFilter() }, onMenu) { id ->
                            if (id in state.sessions) openSession(hostKey, id)
                            else plugins.runRpc {
                                if (endpoint.findSession(id, hostKey) != null) openSession(hostKey, id)
                                else onError("会话不存在")
                            }
                        }
                        page == TopTab.Plugins -> PluginDirectory(state.plugins, pluginActions, pins, connected,
                            ::persist) { openPlugin(it, PluginOrigin.Directory) }
                        page == TopTab.Hosts -> HostStatusScreen(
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
                            hosts = hosts,
                            statuses = statuses,
                            connect = app::connect,
                            pair = { picker = true },
                            toggleAppearance = {
                                app.updateSettings { it.copy(appearance = if (palette.dark) Appearance.Light else Appearance.Dark) }
                            },
                            settings = {
                                SettingsScreen(
                                    updater = app.updater,
                                    autoCheck = settings.autoCheckUpdates,
                                    onAutoCheck = { enabled -> app.updateSettings { it.copy(autoCheckUpdates = enabled) } },
                                    customUrl = settings.customUpdateUrl,
                                    onSource = { url -> app.updateSettings { it.copy(customUpdateUrl = url) } },
                                    endpoint = endpoint,
                                    appearance = settings.appearance,
                                    onAppearanceChanged = { appearance -> app.updateSettings { it.copy(appearance = appearance) } },
                                    deviceName = settings.deviceName,
                                    onDeviceNameChanged = { name -> app.updateSettings { it.copy(deviceName = name) } },
                                    reconnectEnabled = settings.reconnectEnabled,
                                    onReconnectChanged = { enabled -> app.updateSettings { it.copy(reconnectEnabled = enabled) } },
                                    onError = onError,
                                )
                            },
                        )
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
                                    ActionPill("重试打开会话", icon = "refresh-cw", enabled = connected) { restoreAttempt++ }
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
                                pluginActions = actionsSheet,
                                onQuick = { quick = it },
                                onReading = { readingCollapsed = it },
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
                                    pluginActions = actionsSheet,
                                    onQuick = { quick = it },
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
                CompositionLocalProvider(LocalWindowClass provides window) {
                    Row(Modifier.fillMaxSize()) {
                        TetherNavigationRail(selected, state.plugins.filter { it.independent }, ::navigate,
                            { openPlugin(it, PluginOrigin.DockPin) }, activePluginId = activePlugin?.id ?: right?.id ?: tab?.id,
                            pendingCount = state.pendingCount, pluginsEnabled = connected)
                        Box(Modifier.weight(1f)) {
                            ParallaxContextDrawer(drawerWidth,
                                drawerAvailable, drawerActive, onMenu, drawerContent) {
                                Box(Modifier.fillMaxSize().clipToBounds()) {
                                    Row(Modifier.fillMaxSize()) {
                                        if (layout.dockedLeft == LeftPane.Sessions) Box(Modifier.width(layout.leftWidth)) { drawerContent() }
                                        left?.let { plugins.Panel(connection, pluginLayout, it, Modifier.width(layout.leftWidth).fillMaxHeight()) }
                                        // 只让主画布避让底栏，抽屉、侧栏和独立弹层不继承这段留白。
                                        CompositionLocalProvider(LocalFloatingDockInset provides dockInset) {
                                            Column(Modifier.weight(1f).fillMaxHeight()) { main() }
                                        }
                                        right?.let { plugins.Panel(connection, pluginLayout, it, Modifier.width(layout.rightWidth).fillMaxHeight()) }
                                    }
                                    if (showDock) {
                                        val bottom = Modifier.align(Alignment.BottomCenter)
                                        if (readingCollapsed) Box(bottom.width(132.dp).height(DockHandleHeight).clip(CircleShape)
                                            .clickable(onClickLabel = "显示导航") { readingCollapsed = false },
                                            contentAlignment = Alignment.Center) {
                                            Box(Modifier.size(56.dp, 5.dp).background(palette.textMuted, CircleShape))
                                        } else FloatingDock(selected, pinned, state.pendingCount,
                                            modifier = bottom.offset(y = FloatingDockHeight - dockInset),
                                            onNavigate = { target ->
                                                if (target is TopTab.PinnedPlugin) {
                                                    if (connected) openPlugin(PluginDrawerEntry(pinned.first { it.id == target.id }), PluginOrigin.DockPin)
                                                    else onError("请先连接主机")
                                                } else navigate(target)
                                            },
                                            unpin = { persist(pins - it) },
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

    var pairingLink by mutableStateOf<String?>(null)
    var sessionTarget by mutableStateOf<SessionTarget?>(null)
    private val sessions = mutableMapOf<Pair<String, String?>, ConversationState>()

    fun session(host: String, id: String?): ConversationState =
        sessions.getOrPut(host to id) { ConversationState(host, viewModelScope) }

    fun forget(host: String, id: String?) {
        sessions.remove(host to id)
    }
}

internal enum class HomeBack { Picker, Drawer, PluginOverlay, Inspector, PluginPanel, PluginSidebar, Tab, Plugin, Secondary, Exit }

internal fun homeBackAction(
    page: TopTab,
    showPicker: Boolean,
    drawerActive: Boolean,
    pluginActive: Boolean,
    inspectorOpen: Boolean,
    panelOpen: Boolean = false,
    tabOpen: Boolean = false,
    sidebarOpen: Boolean = false,
    overlayOpen: Boolean = false,
): HomeBack = when {
    showPicker -> HomeBack.Picker
    drawerActive -> HomeBack.Drawer
    overlayOpen -> HomeBack.PluginOverlay
    inspectorOpen && !tabOpen -> HomeBack.Inspector
    panelOpen -> HomeBack.PluginPanel
    sidebarOpen -> HomeBack.PluginSidebar
    tabOpen -> HomeBack.Tab
    pluginActive -> HomeBack.Plugin
    page != TopTab.Chat -> HomeBack.Secondary
    else -> HomeBack.Exit
}
