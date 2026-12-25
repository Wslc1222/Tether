package xyz.tether.mobile

import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class AdaptiveLayoutTest {
    private val inspector = SupportingPaneTarget.SessionInspector("s")
    private val plugin = SupportingPaneTarget.PluginSlotPane(PluginSlot("tools", "right_panel"))

    @Test
    fun windowsUseTheirOwnWidthAndOverlaySecondaryContentBelowExpanded() {
        val compact = computePaneLayout(599.dp, pluginLeftOpen = true, supportingPane = inspector)
        assertEquals(TetherWindowClass.Compact, compact.windowClass)
        assertEquals(0.dp, compact.railWidth)
        assertEquals(599.dp, compact.mainWidth)
        assertEquals(SupportingPanePlacement.Sheet, compact.supportingPlacement)

        val medium = computePaneLayout(600.dp, supportingPane = inspector)
        assertEquals(TetherWindowClass.Medium, medium.windowClass)
        assertEquals(72.dp, medium.railWidth)
        assertEquals(528.dp, medium.readingWidth)
        assertEquals(SupportingPanePlacement.Popover, medium.supportingPlacement)

        val tablet = computePaneLayout(839.dp, pluginLeftOpen = true, supportingPane = plugin)
        assertEquals(TetherWindowClass.Medium, tablet.windowClass)
        assertEquals(LeftPane.Plugin, tablet.dockedLeft)
        assertEquals(503.dp, tablet.readingWidth)
        assertEquals(SupportingPanePlacement.Sheet, tablet.supportingPlacement)

        val dock = computePaneLayout(812.dp, supportingPane = plugin, rightPaneWidth = 320.dp)
        assertEquals(SupportingPanePlacement.Docked, dock.supportingPlacement)
        assertEquals(MIN_MAIN_PANE_WIDTH, dock.mainWidth)
        assertEquals(LeftPane.None, dock.dockedLeft)
        val expanded = computePaneLayout(840.dp)
        assertEquals(TetherWindowClass.Expanded, expanded.windowClass)
        assertEquals(64.dp, expanded.railWidth)
        assertEquals(LeftPane.Sessions, expanded.dockedLeft)
        assertEquals(480.dp, expanded.mainWidth)
    }

    @Test
    fun focusTemporarilyDisplacesSessionsWithoutChangingTheUserPreference() {
        val state = SupportingPaneState()
        state.open(inspector)
        val narrow = computePaneLayout(1139.dp, supportingPane = state.target)
        assertEquals(LeftPane.None, narrow.dockedLeft)
        assertEquals(SupportingPanePlacement.Docked, narrow.supportingPlacement)
        assertEquals(360.dp, narrow.rightWidth)
        assertEquals(715.dp, narrow.mainWidth)

        val exact = computePaneLayout(1140.dp, supportingPane = state.target)
        assertEquals(296.dp, exact.leftWidth)
        assertEquals(420.dp, exact.mainWidth)
        assertEquals(560.dp, computePaneLayout(1280.dp, supportingPane = state.target).mainWidth)

        state.close()
        val restored = computePaneLayout(1139.dp, supportingPane = state.target)
        assertEquals(LeftPane.Sessions, restored.dockedLeft)
        assertEquals(720.dp, restored.readingWidth)
        assertEquals(LeftPane.None, computePaneLayout(1139.dp, sessionsVisible = false).dockedLeft)
    }

    @Test
    fun dockingDependsOnRequestedWidthNotAFixedWindowThreshold() {
        for (width in listOf(1159, 1160)) {
            val normal = computePaneLayout(width.dp, supportingPane = inspector)
            assertEquals(LeftPane.Sessions, normal.dockedLeft)
            val wider = computePaneLayout(width.dp, supportingPane = plugin, rightPaneWidth = 380.dp)
            assertEquals(if (width == 1159) LeftPane.None else LeftPane.Sessions, wider.dockedLeft)
        }
        assertEquals(SupportingPanePlacement.Sheet, computePaneLayout(843.dp, supportingPane = inspector).supportingPlacement)
        assertEquals(420.dp, computePaneLayout(844.dp, supportingPane = inspector).mainWidth)
    }

    @Test
    fun pluginReplacesSessionsAndReturnsAfterTheRightPanelCloses() {
        fun layout(width: Int, right: Int) = computePaneLayout(
            width.dp, pluginLeftOpen = true, supportingPane = plugin, rightPaneWidth = right.dp,
        )
        val small = layout(840, 320)
        assertEquals(LeftPane.None, small.dockedLeft)
        assertEquals(320.dp, small.rightWidth)
        assertEquals(456.dp, small.mainWidth)
        val sheet = layout(840, 520)
        assertEquals(SupportingPanePlacement.Sheet, sheet.supportingPlacement)
        assertEquals(0.dp, sheet.rightWidth)
        assertEquals(LeftPane.Plugin, sheet.dockedLeft)
        assertEquals(420.dp, layout(1004, 520).mainWidth)
        assertEquals(LeftPane.None, layout(1267, 520).dockedLeft)
        assertEquals(420.dp, layout(1268, 520).mainWidth)
        for (right in listOf(320, 520)) {
            val wide = layout(1280, right)
            assertEquals(LeftPane.Plugin, wide.dockedLeft)
            assertEquals(264.dp, wide.leftWidth)
            assertEquals((952 - right).dp, wide.mainWidth)
        }
        val restored = computePaneLayout(840.dp, pluginLeftOpen = true)
        assertEquals(LeftPane.Plugin, restored.dockedLeft)
        assertEquals(512.dp, restored.mainWidth)
    }

    @Test
    fun everyDockedConfigurationPreservesReadableWidthAndAccountsForAllSpace() {
        for (width in listOf(320, 420, 599, 600, 839, 840, 1003, 1004, 1159, 1160, 1280, 1600)) {
            for (right in listOf(280, 320, 360, 520, 720)) {
                for (left in listOf(false, true)) {
                    val spec = computePaneLayout(
                        width.dp, pluginLeftOpen = left, supportingPane = plugin, rightPaneWidth = right.dp,
                    )
                    assertTrue(spec.toString(), spec.mainWidth >= minOf(420.dp, width.dp))
                    assertEquals(width.dp, spec.railWidth + spec.leftWidth + spec.mainWidth + spec.rightWidth)
                }
            }
        }
    }

    @Test
    fun supportingPaneRestoresOnlyAnOpenTargetWithinTheCurrentContext() {
        val state = SupportingPaneState()
        state.open(inspector)
        state.open(plugin)
        state.open(plugin)
        assertEquals(plugin, state.target)
        state.close()
        assertEquals(inspector, state.target)
        state.open(plugin)
        state.close(inspector)
        assertEquals(plugin, state.target)
        state.close()
        assertEquals(SupportingPaneTarget.None, state.target)
        state.open(plugin)
        state.open(inspector)
        state.clear()
        state.close()
        assertEquals(SupportingPaneTarget.None, state.target)
    }

    @Test
    fun railExcludesHeaderOnlyPluginsAndDisabledEntries() {
        val plugins = WireJson.decodeFromString<List<PluginSummary>>(
            """[
                {"id":"group","enabled":true,"entries":{"rail":{"target":"main_view"}}},
                {"id":"diff","enabled":true,"slots":["right_panel"],"entries":{"header_actions":[{"id":"toggle_diff"}]}},
                {"id":"tasks","enabled":false,"entries":{"rail":{"target":"main_view"}}},
                {"id":"tools","enabled":true,"entries":{"rail":{"target":"right_panel"}}}
            ]"""
        )
        assertEquals(listOf("group", "tools"), railEntries(plugins).map { it.first.id })
    }
}
