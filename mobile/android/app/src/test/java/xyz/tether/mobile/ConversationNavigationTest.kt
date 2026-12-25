package xyz.tether.mobile

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class ConversationNavigationTest {
    @Test
    fun drawerClampsSpringOvershootAtBothEndsWithoutChangingDragPosition() {
        assertEquals(0f, safeDrawerProgress(-.006f), 0f)
        assertEquals(.45f, safeDrawerProgress(.45f), 0f)
        assertEquals(1f, safeDrawerProgress(1.008f), 0f)
    }

    @Test
    fun drawerClaimsOnlyUnconsumedHorizontalSwipesOutsideTheBackEdge() {
        fun start(dx: Float, dy: Float = 0f, x: Int = 160, open: Boolean = false, consumed: Boolean = false) =
            drawerDragStart(open, x.dp, Offset(dx, dy), slop = 8f, consumed = consumed)

        assertEquals(DrawerDrag.Ignore, start(32f, x = 23))
        assertEquals(DrawerDrag.Claim, start(32f, x = 24))
        assertEquals(DrawerDrag.Claim, start(32f))
        assertEquals(DrawerDrag.Wait, start(4f))
        assertEquals(DrawerDrag.Ignore, start(12f, dy = 36f))
        assertEquals(DrawerDrag.Ignore, start(-32f))
        assertEquals(DrawerDrag.Ignore, start(32f, consumed = true))
        assertEquals(DrawerDrag.Ignore, start(-32f, open = true, consumed = true))
        assertEquals(DrawerDrag.Claim, start(-32f, open = true))
        assertEquals(DrawerDrag.Claim, start(-32f, x = 370, open = true))
    }

    @Test
    fun navigationBackConsumesOnlyTheFrontLayer() {
        fun conversation(drawer: Boolean, plugin: Boolean, inspector: Boolean) =
            homeBackAction(TopTab.Chat, false, drawer, plugin, inspector)

        assertEquals(HomeBack.Drawer, conversation(true, true, true))
        assertEquals(HomeBack.Drawer, conversation(true, true, false))
        assertEquals(HomeBack.Plugin, conversation(false, true, false))
        assertEquals(HomeBack.Exit, conversation(false, false, false))
        assertEquals(HomeBack.Picker, homeBackAction(TopTab.Hosts, true, false, false, false))
        assertEquals(HomeBack.Secondary, homeBackAction(TopTab.Hosts, false, false, false, false))
        assertEquals(HomeBack.Secondary, homeBackAction(TopTab.Inbox, false, false, false, false))
        assertEquals(HomeBack.Plugin, homeBackAction(TopTab.Hosts, false, false, true, false))
    }

    @Test
    fun layoutAndSessionSwitchesKeepDraftsAndQuestionProgressIsolatedByHost() {
        val store = ConversationStore()
        val editing = store.session("mac-a", "s")
        editing.draft = "保留草稿"
        editing.pane.open(SupportingPaneTarget.SessionInspector("s"))
        val question = requireNotNull(editing.question(ControlKey("turn", "q")))
        question.page = 1
        question.custom["detail"] = "仅内存"
        val firstTurn = store.session("mac-a", null)
        firstTurn.preparedSessionId = "pending"
        firstTurn.draft = "首轮"

        assertEquals("", store.session("mac-b", "s").draft)
        assertEquals(SupportingPaneTarget.None, store.session("mac-b", "s").pane.target)
        assertEquals("", store.session("mac-a", "other").draft)
        assertNotSame(editing.uploaded, store.session("mac-b", "s").uploaded)
        assertEquals(0, store.session("mac-b", "s").question(ControlKey("turn", "q"))?.page)
        assertEquals("保留草稿", store.session("mac-a", "s").draft)
        assertSame(editing.uploaded, store.session("mac-a", "s").uploaded)
        assertSame(question, store.session("mac-a", "s").question(ControlKey("turn", "q")))
        assertEquals("pending", store.session("mac-a", null).preparedSessionId)
        store.forget("mac-a", "s")
        assertEquals("", store.session("mac-a", "s").draft)
        assertEquals("首轮", store.session("mac-a", null).draft)
    }

    @Test
    fun drawerRetainsWorkspaceActionsWhenRailEntriesAreAlreadyVisible() {
        val plugins = WireJson.decodeFromString<List<PluginSummary>>(
            """[
                {"id":"group","enabled":true,"entries":{"rail":{"target":"main_view"}}},
                {"id":"diff","enabled":true,"entries":{"header_actions":[{"id":"toggle_diff","requires":["workspace"]}]}}
            ]"""
        )
        val actions = PluginActions(null, setOf("workspace"))
        assertEquals(listOf("group", "diff"), sessionListPlugins(plugins, actions, false).map { it.plugin.id })
        assertEquals("toggle_diff", sessionListPlugins(plugins, actions, true).single().action?.str("id"))
        assertTrue(sessionListPlugins(plugins, PluginActions(null), true).isEmpty())
    }

    @Test
    fun pluginOriginsAndDrawerModes() {
        assertEquals(TopTab.Plugins, PluginOrigin.Directory.returnTab())
        for (origin in PluginOrigin.entries - PluginOrigin.Directory) assertEquals(TopTab.Chat, origin.returnTab())
        assertEquals(DrawerMode.Sessions, drawerMode(TopTab.Chat, null))
        assertEquals(DrawerMode.Inbox, drawerMode(TopTab.Inbox, null))
        for (tab in listOf(TopTab.Plugins, TopTab.Hosts)) assertEquals(DrawerMode.None, drawerMode(tab, null))
        fun plugin(mode: String, slots: List<String> = listOf("left_sidebar")) = PluginSummary("p", slots = slots,
            entries = WireJson.decodeFromString("""{"rail":{"sidebar_mode":"$mode"}}"""))
        assertEquals(DrawerMode.None, drawerMode(TopTab.Chat, plugin("none")))
        assertEquals(DrawerMode.None, drawerMode(TopTab.Chat, plugin("plugin", emptyList())))
        assertEquals(DrawerMode.Plugin, drawerMode(TopTab.Chat, plugin("plugin")))
        assertEquals(DrawerMode.Sessions, drawerMode(TopTab.Chat, plugin("sessions")))
    }

    @Test
    fun currentHostOffersRetryOnlyWhenConnectionIsDown() {
        assertEquals(setOf(ConnectionPhase.ERROR, ConnectionPhase.DISCONNECTED, ConnectionPhase.HOST_OFFLINE),
            ConnectionPhase.entries.filter { it.canReconnect }.toSet())
    }

    @Test
    fun normalTextAndStatusColorsMeetAAInBothThemes() {
        for (dark in listOf(false, true)) with(TetherColors(dark)) {
            fun checkPair(label: String, foreground: Color, background: Color) {
                val f = foreground.luminance()
                val b = background.luminance()
                val contrast = (maxOf(f, b) + 0.05) / (minOf(f, b) + 0.05)
                assertTrue("dark=$dark $label 对比度为 $contrast，最低 4.5:1", contrast >= 4.5)
            }
            checkPair("待办角标", pendingBadgeForeground, pendingBadgeBg)
            checkPair("错误容器", errorText, errorSoft)
            checkPair("错误按钮", onError, statusErr)
            checkPair("标题", textPrimary, canvasBg)
            checkPair("正文", textBody, canvasBg)
            checkPair("次要文字", textSecondary, surfaceBg)
            checkPair("辅助文字", textMuted, canvasBg)
            checkPair("禁用标签", textMuted, insetBg)
            checkPair("主按钮", accentFg, button)
            checkPair("链接", markdownLink, canvasBg)
            checkPair("钉选微标", accent, accentSoft)
            checkPair("插件强调色", accentFg, accent)
            checkPair("未选中胶囊", textSecondary, insetBg)
            checkPair("抽屉分组", textSecondary, sidebarBg)
            checkPair("终端代码块", terminalText, terminalBg)
            checkPair("用户气泡", Color.White, userBubble)
            checkPair("柔面按钮", textPrimary, insetBg)
            checkPair("来源", botAccent, warnSoft)
            checkPair("代码", codeText, codeBg)
            checkPair("行内代码", codeText, inlineCodeBg)
            for (tone in listOf(accent, info, warnText, errorText, statusOk, textSecondary, textBody)) {
                checkPair("状态标签 $tone", tone, softBackground(tone))
                checkPair("插件角标 $tone", accentFg, tone)
            }
        }
    }

    @Test
    fun runnerColorsUseWireBrandWithPerThemeFallbackAndAcceptLegacySnapshots() {
        val runners = WireJson.decodeFromString<Snapshot>(
            """{"runners":[
                {"id":"codex","display_name":"Codex","available":true,
                 "brand":{"icon_svg":"<svg/>","accent_light":1193046,"accent_dark":11259375}},
                {"id":"agy","display_name":"Antigravity","available":true,"brand":{"accent_light":0}},
                {"id":"legacy","display_name":"Legacy","available":false}
            ]}"""
        ).runners
        val (codex, agy, legacy) = runners
        val light = TetherColors(false)
        val dark = TetherColors(true)
        assertEquals("<svg/>", codex.brand?.iconSvg)
        assertEquals(Color(0xFF123456), light.runnerColor(codex.id, codex.brand))
        assertEquals(Color(0xFFABCDEF), dark.runnerColor(codex.id, codex.brand))
        assertEquals(Color.Black, light.runnerColor(agy.id, agy.brand))
        assertEquals(dark.textSecondary, dark.runnerColor(agy.id, agy.brand))
        assertEquals(null, legacy.brand)
        assertEquals(light.textSecondary, light.runnerColor(legacy.id, legacy.brand))
    }

    @Test
    fun pendingCardsKeepAReadableViewportWithinTheSpaceAboveTheComposer() {
        assertEquals(80.dp, controlViewportHeight(105.dp))
        assertEquals(60.dp, controlViewportHeight(60.dp))
        assertTrue(controlViewportHeight(360.dp) > 200.dp)
        assertEquals(0.dp, controlViewportHeight(0.dp))
    }

    @Test
    fun regularHeightKeepsMetadataAndBoundsLongDrafts() {
        val normal = conversationHeight(800.dp, imeVisible = false, pending = true)
        assertTrue(normal.showExtras)
        assertEquals(4, normal.draftLines)
        assertEquals(112.dp, normal.draftMaxHeight)
        assertEquals(560.dp, normal.bodyHeight(560.dp))
    }

    @Test
    fun landscapeOrSplitScreenUsesOneRowForInputAndActions() {
        for (height in listOf(360.dp, 220.dp, 120.dp)) {
            val spec = conversationHeight(height, imeVisible = false, pending = false)
            assertFalse(spec.showExtras)
            assertEquals(1, spec.draftLines)
            assertEquals(48.dp, spec.draftMaxHeight)
            val remaining = height - spec.draftMaxHeight - 8.dp
            // 新建页的参数区即便需要滚动，也不与发送按钮争抢高度。
            assertTrue(spec.bodyHeight(remaining) - 50.dp >= 96.dp)
        }
    }

    @Test
    fun imeAndPendingControlsKeepBothScrollableViewports() {
        for (height in listOf(720.dp, 280.dp, 176.dp, 104.dp)) {
            val spec = conversationHeight(height, imeVisible = true, pending = true)
            assertFalse(spec.showExtras)
            assertEquals(1, spec.draftLines)
            val body = spec.bodyHeight(height - 56.dp)
            for (banner in listOf(0.dp, 60.dp)) {
                val available = body - 50.dp - banner
                val controls = controlViewportHeight(available)
                assertTrue(controls >= 80.dp)
                assertTrue(available - controls >= 48.dp)
            }
        }
    }

    @Test
    fun compactNamesKeepHostIdentityAndHideInternalTurnIds() {
        assertEquals("LIANGdeMacBook-Pro", shortHostName("LIANGdeMacBook-Pro.local"))
        assertEquals("Studio", shortHostName("Studio.LOCAL."))
        assertEquals("office.local.net", shortHostName("office.local.net"))
        val names = mapOf("other" to "任务面板", "agent-group" to "智能体群聊", "mobile-bridge" to "手机")
        assertEquals("插件", promptSourceLabel("plugin:agent-group", emptyMap()))
        for (sender in listOf("plugin:agent-group", "plugin:agent-group:123", "plugin:agent-group:summary:abc")) {
            assertEquals("智能体群聊", promptSourceLabel(sender, names))
        }
        assertEquals("任务面板", promptSourceLabel("plugin:other:55", names))
        assertEquals("手机", promptSourceLabel("plugin:mobile-bridge", names))
        assertEquals("Dot", promptSourceLabel("Dot", names))
    }

    @Test
    fun ordinaryDraftsGrowToFiveLinesWithoutCrowdingPendingActions() {
        for (ime in listOf(false, true)) {
            val layout = conversationHeight(420.dp, imeVisible = ime, pending = false)
            assertEquals(5, layout.draftLines)
            assertTrue(layout.draftMaxHeight >= 22.dp * 5 + 16.dp)
        }
        assertEquals(1, conversationHeight(420.dp, imeVisible = true, pending = true).draftLines)
    }

    @Test
    fun workspacePathKeepsTheProjectAndItsParent() {
        assertEquals("~/Developer/Tether", shortWorkspacePath("/Users/example/Developer/Tether"))
        assertEquals("~/…/Developer/Tether", shortWorkspacePath("/Users/example/src/Developer/Tether/"))
        assertEquals("/…/开发/项目", shortWorkspacePath("/Volumes/Data/开发/项目"))
        assertEquals("~", shortWorkspacePath("/Users/example"))
        assertEquals("/", shortWorkspacePath("/"))
        assertEquals("src/mobile", shortWorkspacePath("src/mobile"))
    }

    @Test
    fun inboxMatchesLegacyOriginAndCombinesWorkspaceAndSource() {
        val origin = WireJson.decodeFromString<SessionOrigin>("""{"type":"brain","brain_id":"assistant"}""")
        val session = Session("s", "会话", "repo", "runner", origin)
        val filter = InboxFilter(workspace = "repo", source = "assistant")
        assertTrue(filter.accepts(session))
        assertFalse(filter.accepts(session.copy(workspaceId = "other")))
        assertFalse(filter.accepts(session.copy(origin = SessionOrigin())))
    }
}
