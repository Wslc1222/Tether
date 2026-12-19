package xyz.tether.mobile

import androidx.compose.material3.DrawerValue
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
    fun navigationBackConsumesOnlyTheFrontLayer() {
        fun conversation(drawer: Boolean, plugin: Boolean, inspector: Boolean) =
            homeBackAction(HomePage.Conversation, false, drawer, plugin, inspector)

        assertEquals(HomeBack.Inspector, conversation(true, true, true))
        assertEquals(HomeBack.Drawer, conversation(true, true, false))
        assertEquals(HomeBack.Plugin, conversation(false, true, false))
        assertEquals(HomeBack.Exit, conversation(false, false, false))
        assertEquals(HomeBack.Picker, homeBackAction(HomePage.HostsFromStatus, true, false, false, false))
        assertEquals(HomeBack.Secondary, homeBackAction(HomePage.Status, false, false, false, false))
        assertEquals(HomeBack.Secondary, homeBackAction(HomePage.Settings, false, false, false, false))
        assertEquals(HomeBack.Secondary, homeBackAction(HomePage.Status, false, false, true, false))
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
    fun drawerConsumesBackDuringOpeningAndWhileOpen() {
        assertTrue(drawerConsumesBack(DrawerValue.Closed, DrawerValue.Open))
        assertTrue(drawerConsumesBack(DrawerValue.Open, DrawerValue.Closed))
        assertFalse(drawerConsumesBack(DrawerValue.Closed, DrawerValue.Closed))
    }

    @Test
    fun backingOutOfHostPickerRestoresItsOrigin() {
        val fromStatus = HomePage.Status.openHostPicker()
        assertTrue(fromStatus.isHostPicker)
        assertEquals(HomePage.Status, fromStatus.openHostPicker().backFromHostPicker())
        assertEquals(HomePage.Conversation, HomePage.Conversation.openHostPicker().backFromHostPicker())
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
            checkPair("主按钮", accentFg, accent)
            checkPair("来源", botAccent, warnSoft)
            checkPair("代码", codeText, codeBg)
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
        assertEquals(dark.runnerAgy, dark.runnerColor(agy.id, agy.brand))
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
}
