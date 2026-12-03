package xyz.tether.mobile

import androidx.compose.material3.DrawerValue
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
    fun pendingBadgeMeetsNormalTextContrastInBothThemes() {
        for (dark in listOf(false, true)) {
            val palette = TetherColors(dark)
            val contrast = (palette.statusWarn.luminance() + 0.05) / (palette.pendingBadgeForeground.luminance() + 0.05)
            assertTrue("待办角标最低对比度为 4.5:1，实际为 $contrast", contrast >= 4.5)
        }
    }

    @Test
    fun pendingCardsKeepAReadableViewportWithinTheSpaceAboveTheComposer() {
        assertEquals(80.dp, controlViewportHeight(105.dp))
        assertEquals(60.dp, controlViewportHeight(60.dp))
        assertTrue(controlViewportHeight(360.dp) > 200.dp)
        assertEquals(0.dp, controlViewportHeight(0.dp))
    }
}
