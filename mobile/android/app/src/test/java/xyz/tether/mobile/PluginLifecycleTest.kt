package xyz.tether.mobile

import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import java.io.IOException
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class PluginLifecycleTest {
    private fun obj(json: String) = WireJson.parseToJsonElement(json).jsonObject

    @Test fun incompatibleDefaultsAreSafeForBothRenderingAndSubmission() {
        val form = PluginForm(obj("""{"request_id":"r","dialog":{"fields":[
            {"key":"title","kind":"text","default":{}},
            {"key":"body","kind":"textarea","default":[]},
            {"key":"n","kind":"number","default":{}},
            {"key":"ok","kind":"boolean","default":"true"},
            {"key":"mode","kind":"select","default":[]},
            {"key":"w","kind":"workspace","default":null},
            {"key":"r","kind":"runner","default":42},
            {"key":"b","kind":"bot","default":false},
            {"key":"notes","kind":"textarea","default":"first\nsecond"},
            {"key":"flag","kind":"boolean","default":true}
        ]}}"""))
        assertEquals("",form.values.getValue("body").content)
        assertEquals(JsonNull,form.values["mode"])
        assertEquals(obj("""{"title":"","body":"","n":"","ok":false,"mode":null,"w":null,
            "r":null,"b":null,"notes":"first\nsecond","flag":true}"""),form.response(true)?.obj("values"))
    }

    @Test fun numericBoundsAndFractionalStepsUseMinAsOrigin() {
        val form = PluginForm(obj("""{"request_id":"r","dialog":{"fields":[
            {"key":"v","label":"数值","kind":"number","min":0.1,"max":0.7,"step":0.2,"default":0.3}
        ]}}"""))
        assertEquals(JsonPrimitive(0.3),form.response(true)?.obj("values")?.get("v"))
        for (bad in listOf("-0.1","0.9","0.4")) {
            form.values["v"] = JsonPrimitive(bad)
            assertNull(form.begin(true))
            assertFalse(form.submitting)
            assertNotNull(form.error)
        }
        for (good in listOf("0.1","0.5","0.7")) {
            form.values["v"] = JsonPrimitive(good)
            assertNotNull(form.response(true))
        }
    }

    @Test fun submitIsExclusiveAndRetryPreservesTheForm() {
        val form = PluginForm(obj("""{"request_id":"a","dialog":{"fields":[{"key":"x","kind":"text"}]}}"""))
        form.values["x"] = JsonPrimitive("已修改")
        val initial = form.begin(true)
        assertNotNull(initial)
        assertNull(form.begin(true))
        assertNull(form.begin(false))
        assertFalse(form.finish(IOException("发送超时")))
        assertEquals("发送超时",form.error)
        assertEquals(initial,form.begin(true))
        assertTrue(form.finish(null))
        val expired = PluginForm(form.request)
        assertNotNull(expired.begin(false))
        assertTrue(expired.finish(RemoteCallException("not_found","已过期")))
    }

    @Test fun dialogsExpireOnDisconnectOrAuthenticationBoundary() {
        val dialogs = PluginDialogs()
        val connected = EndpointState(hostKey = "mac",phase = ConnectionPhase.CONNECTED,authentication = 1)
        val form = PluginForm(obj("""{"request_id":"a","dialog":{"fields":[]}}"""))
        for (next in listOf(
            connected.copy(phase = ConnectionPhase.RECONNECTING),
            connected.copy(authentication = 2),
            connected.copy(sessionState = SessionState(snapshotGeneration = 1)),
            connected.copy(hostKey = "other")
        )) {
            dialogs.bind(connected).add(form)
            assertSame(form,dialogs.bind(connected.copy(rttMs = 2)).single())
            assertTrue(dialogs.bind(next).isEmpty())
            assertTrue(dialogs.bind(connected).isEmpty())
        }
    }

    private val old = obj("""{"kind":"diff_editor","key":"source","path":"old.txt","revision":4,"modified":"old"}""")
    private val fresh = obj("""{"kind":"diff_editor","key":"source","path":"new.txt","revision":1,"modified":"new","sync_mode":"reset"}""")

    @Test fun restartedPluginAcceptsLowerRevisionAndDropsAllOldSlotRoots() {
        for (stop in listOf("stopped","crashed")) {
            val cache = PluginEditors()
            val plugin = PluginSummary("p",enabled = true,state = "running")
            var state = SessionState(plugins = listOf(plugin),pluginViews = mapOf(
                PluginSlot("p","right_panel") to old,PluginSlot("p","command_tab") to old))
            cache.bind("p",state.pluginRun("p"))
            val former = cache.document("p",old)
            former.edit(TextFieldValue("local"))
            // 模拟两帧之间没有 Compose 重组。
            for (phase in listOf(stop,"running")) {
                state = SessionReducer.apply(state,AppFrame.Event(state.latestSeq+1,"plugins.changed",
                    obj("""{"plugin_id":"p","change":"state","plugin":{"id":"p","enabled":true,"state":"$phase"}}""")))
            }
            assertTrue(state.pluginViews.isEmpty())
            cache.bind("p",state.pluginRun("p"))
            val current = cache.document("p",fresh)
            assertNotSame(former,current)
            assertEquals("new.txt",current.spec.str("path"))
            assertEquals("new",current.field.text)
        }
    }

    @Test fun editorSurvivesBadgeUpdatesButNotStreamOrSnapshotReplacement() {
        val cache = PluginEditors()
        val plugin = PluginSummary("p",enabled = true,state = "running")
        val original = SessionState(plugins = listOf(plugin),streamId = "a")
        cache.bind("p",original.pluginRun("p"))
        val doc = cache.document("p",old)
        val update = original.withPlugins(listOf(plugin.copy(railBadge = obj("""{"dot":true}"""))))
        cache.bind("p",update.pluginRun("p"))
        assertSame(doc,cache.document("p",old))
        cache.bind("p",original.copy(streamId = "b").pluginRun("p"))
        val replacement = cache.document("p",fresh)
        assertNotSame(doc,replacement)
        cache.bind("p",original.copy(streamId = "b",snapshotGeneration = 1).pluginRun("p"))
        assertNotSame(replacement,cache.document("p",fresh))
    }

    @Test fun otherSlotReadsLiveTextWithLocalInputsTakingPrecedence() {
        val editors = PluginEditors()
        val tab = PluginSlot("p","command_tab")
        val panel = PluginSlot("p","right_panel")
        val shared = editors.document(tab.id,old)
        shared.edit(TextFieldValue("编辑后全文"))
        val keys = listOf("source","absent")
        assertEquals(obj("""{"source":"编辑后全文"}"""),editors.collectInputs(panel.id,keys,emptyMap(),emptyMap()))
        assertTrue(editors.collectInputs("other",keys,emptyMap(),emptyMap()).isEmpty())
        val mounted = mapOf("source" to PluginDocument(fresh))
        assertEquals("new",editors.collectInputs(panel.id,keys,emptyMap(),mounted).str("source"))
        val draft = PluginDraft().apply { edit(TextFieldValue("表单"),false) }
        assertEquals("表单",editors.collectInputs(panel.id,keys,mapOf("source" to draft),mounted).str("source"))
    }

    @Test fun navigationUsesDestinationInsteadOfActionOwner() {
        fun route(params: String): PluginDestination? {
            val frame = WireJson.decodeFromString<AppFrame>(
                """{"type":"event","seq":0,"event":"plugins.surface_event","data":{"plugin_id":"sender","kind":"navigate","params":$params}}"""
            ) as AppFrame.Event
            return SessionReducer.apply(SessionState(latestSeq = 15),frame).pendingSurfaces.single().destination()
        }
        assertEquals(PluginDestination.MainView("agent-group"),route("""{"view":"plugin:agent-group"}"""))
        assertEquals(PluginDestination.MainView("p"),route("""{"view":"plugin","plugin_id":"p"}"""))
        assertEquals(PluginDestination.Command("abc"),route("""{"view":"command","session_id":"abc"}"""))
        assertEquals(PluginDestination.Command(null),route("""{"view":"command"}"""))
        assertEquals(PluginDestination.Plugins,route("""{"view":"plugins"}"""))
        assertEquals(PluginDestination.Hosts,route("""{"view":"settings"}"""))
    }

    @Test fun backgroundCommandTabKeepsMetadataAndCanBeRefocused() {
        val windows = PluginWindows()
        val tab = PluginSlot("p","command_tab")
        val other = PluginSlot("other","command_tab")
        windows.show(other)
        val params = obj("""{"open":true,"focus":false,"title":"文件","icon":"file-diff","badge":"2","badge_tone":"warning"}""")
        windows.update(tab,params)
        assertEquals(other, windows.tab)
        assertEquals(params,windows.params[tab])
        windows.update(tab,obj("""{"open":true,"focus":false,"badge":"3"}"""))
        windows.show(tab)
        assertEquals(tab, windows.tab)
        windows.collapseTab()
        assertNull(windows.tab)
        assertTrue(tab in windows.params)
        windows.show(tab)
        assertEquals("文件",windows.params.getValue(tab).str("title"))
        assertEquals("3",windows.params.getValue(tab).str("badge"))
        windows.update(tab,obj("""{"open":false}"""))
        assertFalse(tab in windows.params)
        assertTrue(other in windows.params)
        assertNull(windows.tab)
    }

    private val panel = PluginSlot("tools", "right_panel")
    private val tabSlot = PluginSlot("tools", "command_tab")
    private val tool = PluginSummary("tools", enabled = true, state = "running",
        slots = listOf("right_panel", "command_tab", "popover"), panelWidth = 520)
    private val connected = EndpointState(hostKey = "mac", phase = ConnectionPhase.CONNECTED, authentication = 7,
        sessionState = SessionState(plugins = listOf(tool), streamId = "stream"))

    @Test fun oneLogicalSlotMovesAcrossSheetDialogAndDockWithoutVisibilityChurn() {
        val windows = PluginWindows()
        val mounts = PluginMounts()
        windows.show(panel)
        for ((i, width) in listOf(412, 768, 840, 1280, 1004, 412).withIndex()) {
            val layout = windows.layout(width.dp, listOf(tool), true)
            val place = when (width) {
                412 -> SlotPlace.Stage
                768 -> SlotPlace.Dialog
                1280, 1004 -> SlotPlace.Right
                else -> SlotPlace.Sheet
            }
            assertEquals(mapOf(panel to place), layout.positions)
            val delta = mounts.reconcile(connected, layout)
            assertEquals(if (i == 0) setOf(panel) else emptySet(), delta.mount)
            assertTrue(delta.unmount.isEmpty())
        }
        windows.close(panel)
        val empty = windows.layout(1280.dp, listOf(tool), true)
        assertEquals(setOf(panel), mounts.reconcile(connected, empty).unmount)
        assertTrue(mounts.reconcile(connected, empty).unmount.isEmpty())
    }

    @Test fun drawerDefersNativePluginWindowsUntilDismissed() {
        val windows = PluginWindows()
        val modal = PluginSlot(tool.id, "modal")
        val plugins = listOf(tool.copy(slots = tool.slots + modal.slot))
        windows.show(panel)
        windows.show(modal)
        assertTrue(windows.layout(680.dp, plugins, true, drawerOpen = true).positions.isEmpty())
        val revealed = windows.layout(680.dp, plugins, true)
        assertEquals(modal, revealed.at(SlotPlace.Modal))
        assertEquals(panel, revealed.at(SlotPlace.Dialog))
        fun back(open: Boolean) = homeBackAction(TopTab.Chat, false, open, true, true, overlayOpen = true)
        assertEquals(HomeBack.Drawer, back(true))
        assertEquals(HomeBack.PluginOverlay, back(false))
    }

    @Test fun compactStageAndDrawerKeepTheirDeclaredSlots() {
        val owner = tool.copy(slots = listOf("main_view", "left_sidebar", "popover", "command_tab"))
        val windows = PluginWindows()
        windows.openMain(owner, false)
        val sidebar = PluginSlot(owner.id, "left_sidebar")
        windows.show(sidebar)
        fun layout(width: Int) = windows.layout(width.dp, listOf(owner), false)
        assertEquals(sidebar, layout(399).at(SlotPlace.Drawer))
        assertEquals(sidebar, layout(1100).at(SlotPlace.Left))
        windows.dismissSidebar()
        val popover = PluginSlot(owner.id, "popover")
        windows.show(popover)
        assertEquals(mapOf(popover to SlotPlace.Stage), layout(399).positions)
        windows.close(popover)
        assertEquals("main_view", layout(399).at(SlotPlace.Main)?.slot)
        val tab = PluginSlot(owner.id, "command_tab")
        windows.show(tab)
        assertEquals(tab, layout(399).at(SlotPlace.Tab))
    }

    @Test fun pluginSidebarReplacesSessionsAndRestoresAfterNarrowDock() {
        val windows = PluginWindows()
        val owner = tool.copy(slots = tool.slots + listOf("main_view", "main_header", "left_sidebar"),
            entries = obj("""{"rail":{"target":"main_view","sidebar_mode":"plugin","hide_host_header":true}}"""))
        val sidebar = PluginSlot("tools","left_sidebar")
        windows.openMain(owner, true)
        windows.show(panel)
        val wide = windows.layout(1280.dp, listOf(owner), true)
        assertEquals(LeftPane.Plugin, wide.panes.dockedLeft)
        assertEquals(264.dp, wide.panes.leftWidth)
        assertEquals(432.dp, wide.panes.mainWidth)
        assertEquals(sidebar, wide.at(SlotPlace.Left))
        assertEquals(PluginSlot("tools","main_header"), wide.at(SlotPlace.Header))
        assertEquals(PluginSlot("tools","main_view"), wide.at(SlotPlace.Main))
        val narrow = windows.layout(1004.dp, listOf(owner), true)
        assertEquals(LeftPane.None, narrow.panes.dockedLeft)
        assertEquals(420.dp, narrow.panes.mainWidth)
        assertEquals(panel, narrow.at(SlotPlace.Right))
        windows.close(panel)
        assertEquals(sidebar, windows.layout(1004.dp, listOf(owner), true).at(SlotPlace.Left))
        for ((mode, expected) in listOf("sessions" to LeftPane.Sessions, "none" to LeftPane.None)) {
            val other = owner.copy(entries = obj("""{"rail":{"target":"main_view","sidebar_mode":"$mode"}}"""))
            windows.openMain(other, true)
            assertEquals(expected, windows.layout(1280.dp, listOf(other), true).panes.dockedLeft)
        }
    }

    @Test fun inspectorAndPluginPanelsShareFocusButClosingBackgroundDoesNotStealIt() {
        val windows = PluginWindows()
        val inspector = SupportingPaneTarget.SessionInspector("s")
        windows.pane.open(inspector)
        windows.show(panel)
        assertEquals(panel, windows.right)
        windows.close(panel)
        assertEquals(inspector, windows.pane.target)
        val popover = PluginSlot("tools","popover")
        windows.show(popover)
        assertEquals(popover, windows.layout(1280.dp, listOf(tool), true).at(SlotPlace.Right))
        windows.pane.open(inspector)
        windows.close(popover)
        assertEquals(inspector, windows.pane.target)
        windows.pane.close()
        assertEquals(SupportingPaneTarget.None, windows.pane.target)
    }

    @Test fun restartSnapshotAndReconnectRemountOnlyTheNewGeneration() {
        val windows = PluginWindows()
        val mounts = PluginMounts()
        windows.show(panel)
        val layout = windows.layout(1280.dp, listOf(tool), true)
        fun sync(c: EndpointState) = mounts.reconcile(c, layout)
        assertEquals(setOf(panel), sync(connected).mount)
        assertTrue(sync(connected.copy(rttMs = 85)).mount.isEmpty())
        val stopped = connected.sessionState.withPlugins(listOf(tool.copy(state = "stopped")))
        assertTrue(sync(connected.copy(sessionState = stopped)).mount.isEmpty())
        val running = stopped.withPlugins(listOf(tool))
        assertEquals(setOf(panel), sync(connected.copy(sessionState = running)).mount)
        val replacement = connected.copy(sessionState = running.copy(snapshotGeneration = 2))
        assertEquals(setOf(panel), sync(replacement).mount)
        assertTrue(sync(replacement.copy(phase = ConnectionPhase.RECONNECTING)).unmount.isEmpty())
        assertEquals(setOf(panel), sync(replacement.copy(authentication = 8)).mount)
        val refreshed = sync(replacement.copy(authentication = 9))
        assertEquals(setOf(panel), refreshed.mount)
        assertTrue(refreshed.unmount.isEmpty())
    }

    @Test fun webViewSlotsDefaultToMainAndTransferWithoutUnregisteringTheNewPage() {
        for (spec in listOf("{}", """{"slots":[]}""")) {
            val main = tool.copy(webview = obj(spec))
            assertTrue(main.usesWebView("main_view"))
            assertFalse(main.usesWebView("right_panel"))
        }
        assertFalse(tool.usesWebView("main_view"))
        val preview = tool.copy(webview = obj("""{"entry":"web/index.html","slots":["right_panel","command_tab"]}"""))
        assertFalse(preview.usesWebView("main_view"))
        val windows = PluginWindows()
        val mounts = PluginMounts()
        val c = connected.copy(sessionState = SessionState(plugins = listOf(preview)))
        fun sync(width: Int = 1280, connection: EndpointState = c) =
            mounts.reconcile(connection, windows.layout(width.dp, listOf(preview), true))
        windows.show(panel)
        val initial = sync()
        assertTrue(initial.webChanged)
        assertEquals("tools", initial.web?.id)
        assertFalse(sync(412).webChanged)
        windows.update(tabSlot, obj("""{"open":true,"focus":false,"title":"文档"}"""))
        assertTrue(sync().mount.isEmpty())
        windows.show(tabSlot)
        val move = sync()
        assertEquals(setOf(tabSlot), move.mount)
        assertEquals(setOf(panel), move.unmount)
        assertFalse(move.webChanged)
        assertFalse(move.deactivate)
        windows.show(panel)
        windows.close(tabSlot)
        val back = sync()
        assertEquals(initial.web, back.web)
        assertFalse(back.deactivate)
        assertFalse(back.webChanged)
        val newAuth = c.copy(authentication = 8)
        assertTrue(sync(connection = newAuth).webChanged)
        windows.close(panel)
        assertTrue(sync(connection = newAuth).deactivate)
        assertFalse(sync(connection = newAuth).deactivate)
    }

    @Test fun sidebarDefaultsAndOverridesAgreeOnPhoneAndTablet() {
        fun checkMode(hasLeft: Boolean, declared: String?, expected: DrawerMode, dock: LeftPane) {
            val rail = buildJsonObject {
                put("target", "main_view")
                declared?.let { put("sidebar_mode", it) }
            }
            val owner = tool.copy(
                slots = if (hasLeft) listOf("main_view", "left_sidebar") else listOf("main_view"),
                entries = buildJsonObject { put("rail", rail) },
            )
            assertEquals(expected, drawerMode(TopTab.PinnedPlugin(owner.id), owner))
            val windows = PluginWindows()
            windows.openMain(owner, true)
            assertEquals(dock, windows.layout(1100.dp, listOf(owner), true).panes.dockedLeft)
        }
        checkMode(false, null, DrawerMode.Sessions, LeftPane.Sessions)
        checkMode(true, null, DrawerMode.Plugin, LeftPane.Plugin)
        checkMode(true, "none", DrawerMode.None, LeftPane.None)
        checkMode(true, "sessions", DrawerMode.Sessions, LeftPane.Sessions)
        checkMode(true, "plugin", DrawerMode.Plugin, LeftPane.Plugin)
    }

    @Test fun edgeDragRestoresDisplacedSidebarOnlyAfterThreshold() {
        val owner = tool.copy(slots = tool.slots + listOf("main_view", "left_sidebar"))
        val windows = PluginWindows()
        val sidebar = PluginSlot(owner.id, "left_sidebar")
        windows.openMain(owner, true)
        windows.show(panel)
        fun layout() = windows.layout(1100.dp, listOf(owner), true)
        val displaced = layout()
        assertEquals(panel, displaced.at(SlotPlace.Right))
        assertFalse(sidebar in displaced.positions)
        assertFalse(drawerGestureToggles(open = false, fraction = .15f))
        assertFalse(drawerGestureToggles(open = true, fraction = .9f))
        if (drawerGestureToggles(open = false, fraction = .5f)) windows.toggleSidebar(sidebar, displaced)
        assertEquals(sidebar, layout().at(SlotPlace.Left))
        assertNull(windows.right)
        assertTrue(layout().panes.mainWidth >= MIN_MAIN_PANE_WIDTH)
    }

    @Test fun reopeningAFittingSidebarDoesNotCloseTheRightPanel() {
        val owner = tool.copy(slots = tool.slots + listOf("main_view", "left_sidebar"))
        val windows = PluginWindows()
        val left = PluginSlot(owner.id, "left_sidebar")
        windows.openMain(owner, true)
        windows.show(panel)
        fun layout(width: Int) = windows.layout(width.dp, listOf(owner), true)
        windows.toggleSidebar(left, layout(1280))
        assertEquals(panel, layout(1280).at(SlotPlace.Right))
        windows.toggleSidebar(left, layout(1280))
        assertEquals(left, layout(1280).at(SlotPlace.Left))
        assertEquals(panel, layout(1280).at(SlotPlace.Right))
        windows.toggleSidebar(left, layout(1100))
        assertEquals(left, layout(1100).at(SlotPlace.Left))
        assertNull(windows.right)
    }

    @Test fun switchingWebPluginsActivatesOneOwnerWithoutAStaleNullAndRemountsOnRestart() {
        val web = obj("""{"entry":"web/index.html","slots":["right_panel","command_tab"]}""")
        val first = tool.copy(webview = web)
        val second = first.copy(id = "other")
        val windows = PluginWindows()
        val mounts = PluginMounts()
        var state = SessionState(plugins = listOf(first, second))
        fun sync() = mounts.reconcile(connected.copy(sessionState = state), windows.layout(1280.dp, state.plugins, true))
        windows.show(tabSlot)
        assertEquals(first.id, sync().web?.id)
        val other = PluginSlot(second.id, "right_panel")
        windows.show(other)
        val swapped = sync()
        assertEquals(second.id, swapped.web?.id)
        assertFalse(swapped.deactivate)
        state = state.withPlugins(listOf(first, second.copy(state = "crashed"))).withPlugins(listOf(first, second))
        val restart = sync()
        assertEquals(setOf(other), restart.mount)
        assertNotEquals(swapped.web, restart.web)
        assertTrue(restart.webChanged)
        windows.close(other)
        val restored = sync()
        assertEquals(first.id, restored.web?.id)
        assertFalse(restored.deactivate)
    }

    @Test fun backOnlyDismissesTheForemostVisiblePanelOrTab() {
        fun back(panel: Boolean, drawer: Boolean, tab: Boolean, inspector: Boolean = false) =
            homeBackAction(TopTab.Chat, false, drawer, false, inspector, panelOpen = panel, tabOpen = tab)
        assertEquals(HomeBack.Drawer, back(true, true, true))
        assertEquals(HomeBack.PluginPanel, back(true, false, true))
        assertEquals(HomeBack.Tab, back(false, false, true, inspector = true))
        assertEquals(HomeBack.Inspector, back(false, false, false, inspector = true))
    }

    @Test fun explicitFilePreviewTabWinsOverCoveredPanelAfterUsagePopover() {
        val preview = PluginSummary(
            "file-preview", enabled = true, state = "running", slots = listOf("command_tab", "right_panel"),
            webview = obj("""{"entry":"web/index.html","slots":["right_panel","command_tab"]}"""),
        )
        val usage = PluginSummary("usage-panel", enabled = true, slots = listOf("popover"))
        val plugins = listOf(preview, usage)
        val windows = PluginWindows()
        val mounts = PluginMounts()
        val c = connected.copy(sessionState = SessionState(plugins = plugins))
        val tab = PluginSlot(preview.id, "command_tab")
        val right = PluginSlot(preview.id, "right_panel")
        val popover = PluginSlot(usage.id, "popover")
        fun focus(slot: PluginSlot): PluginLayout {
            windows.show(slot)
            return windows.layout(1280.dp, plugins, true)
        }
        assertEquals(tab, focus(tab).webSlot)
        assertEquals(right, focus(right).webSlot)
        val covered = focus(popover)
        assertEquals(popover, covered.at(SlotPlace.Right))
        mounts.reconcile(c, covered)
        val selected = focus(tab)
        assertEquals(tab, selected.webSlot)
        assertEquals(tab, selected.at(SlotPlace.Tab))
        assertNull(selected.at(SlotPlace.Right))
        assertFalse(right in windows.params)
        assertEquals(setOf(tab), mounts.reconcile(c, selected).mount)
        windows.collapseTab()
        assertNull(windows.layout(1280.dp, plugins, true).webSlot)
    }
}
