package xyz.tether.mobile

import androidx.compose.material3.DrawerValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ConversationNavigationTest {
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
}
