package xyz.tether.mobile

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.take
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertNull
import org.junit.Test
import xyz.tether.mobile.AvatarArt.Bauhaus
import xyz.tether.mobile.AvatarArt.Face
import xyz.tether.mobile.AvatarArt.Pixel
import xyz.tether.mobile.AvatarArt.Tile

class PluginAvatarTest {
    // 固定值来自 avatars.js 的 generator 与 art，含所有 pick，按左上、右上、左下、右下排列。
    private fun checkSeed(
        seed: String, hash: UInt, first: List<UInt>, face: Face, bauhaus: Bauhaus, cells: List<Int>,
    ) {
        assertEquals(hash, avatarHash(seed))
        val random = AvatarRandom(seed)
        val words = List(first.size) { random.next() }
        assertEquals(first, words)
        assertEquals(face, avatarArt(seed, "face"))
        assertEquals(face, avatarArt(seed, ""))
        assertEquals(bauhaus, avatarArt(seed, "bauhaus"))
        assertEquals(Pixel(face.base, cells), avatarArt(seed, "pixel"))
        println("$seed FNV=%08x Mulberry=%s".format(hash.toLong(), words.joinToString(" ") { "%08x".format(it.toLong()) }))
    }

    @Test fun ascii() = checkSeed(
        "member:lead", 0x0856dce5u, listOf(0x4027308du, 0x25f8735eu, 0x6d643c05u, 0xc8edc9b9u),
        Face(0xffacc8, 0xf771a3, 1, -2, 2, 13, 5, false, 0, false),
        Bauhaus(listOf(0x484ac7, 0xff9c69, 0xffda84, 0x242546),
            listOf(Tile(1, 4), Tile(2, 4), Tile(1, 0), Tile(2, 5))),
        listOf(1, 4, 7, 6, 7, 3, 1, 6, 8, 2, 0, 3, 3, 5, 2),
    )

    @Test fun chinese() = checkSeed(
        "规划者", 0x7d926b9cu, listOf(0xadc7d4dcu, 0x4d6b849eu, 0x4a9411c6u, 0xa31586b1u),
        Face(0x8bdce8, 0x42b6ce, 2, -5, 1, 13, 3, true, 1, true),
        Bauhaus(listOf(0x126d66, 0xffc451, 0xff917b, 0x143744),
            listOf(Tile(1, 3), Tile(2, 2), Tile(0, 1), Tile(0, 3))),
        listOf(3, 2, 6, 6, 4, 1, 1, 0, 5, 0, 7, 7, 8, 7, 3),
    )

    @Test fun emoji() = checkSeed(
        "🚀协作", 0xa21bd74au, listOf(0xb9722797u, 0xf888efd1u, 0x247a0485u, 0x5f31fa0du),
        Face(0x8bdce8, 0x42b6ce, 7, -8, -1, 10, 5, false, 5, false),
        Bauhaus(listOf(0x262342, 0xef6d92, 0xb79def, 0x466edb),
            listOf(Tile(0, 2), Tile(0, 4), Tile(2, 5), Tile(3, 5))),
        listOf(9, 1, 3, 1, 7, 6, 9, 7, 9, 7, 0, 0, 3, 5, 4),
    )

    @Test fun logicalSizesAndCorners() {
        assertEquals(listOf(5, 6, 8, 10, 12, 16, 25), listOf(18, 22, 28, 34, 44, 64, 96).map(::avatarRadius))
        assertEquals(18, avatarSize("xs", true))
        assertEquals(listOf(22, 28, 48, 80, 18, 34, 96),
            listOf("xs", "sm", "md", "lg", "18", "34", "96").map { avatarSize(it, false) })
    }

    @Test fun absoluteInsetsAndExplicitExtents() {
        assertEquals(248, PluginAxis(null, 24, null, 316).offset(44))
        assertEquals(274, PluginAxis(18, 24, null, 316).fixed)
        val explicit = PluginAxis(-3, 24, 44, 316)
        assertEquals(44, explicit.fixed)
        assertEquals(-3, explicit.offset(44))
    }

    @Test fun vectorColorPairUsesTrailingAlpha() {
        val pair = buildJsonObject { put("light", "#10203080"); put("dark", "#ffeedd") }
        assertEquals(androidx.compose.ui.graphics.Color(0x80102030), TetherColors(false).pluginColor(pair))
        assertEquals(androidx.compose.ui.graphics.Color(0xffffeedd), TetherColors(true).pluginColor(pair))
    }

    @Test fun visibleOverflowPreservesOuterLabelsAndBadgesEvenWhenDimmed() {
        val shape = RoundedCornerShape(12.dp)
        assertSame(Modifier, Modifier.pluginClip(shape, "visible"))
        val dimmed = Modifier.pluginOpacity(.24f, "visible").pluginClip(shape, "visible")
        assertEquals(Modifier.graphicsLayer(alpha = .24f, clip = false,
            compositingStrategy = CompositingStrategy.ModulateAlpha), dimmed)
        assertEquals(Modifier.clip(shape), Modifier.pluginClip(shape, null))
        assertEquals(Modifier.clip(shape), Modifier.pluginClip(shape, "hidden"))
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test fun mountedAvatarsRefreshSamePathOncePerExpiry() = runTest {
        val cache = PluginImageCache<String>(this, { testScheduler.currentTime }) { it.length }
        val key = PluginImageKey("plugin", "workspace", "avatar.png")
        var bytes = "old"
        var reads = 0
        val images = cache.watch(key) {
            reads++
            delay(10)
            bytes
        }
        val first = async { images.take(2).toList() }
        advanceTimeBy(100)
        bytes = "new"
        val second = async { images.take(2).toList() }
        advanceTimeBy(PLUGIN_IMAGE_TTL_MS - 91)
        assertEquals("old", images.first())
        assertEquals(1, reads)
        advanceTimeBy(1)
        assertNull(cache.current(key))
        assertEquals(listOf("old", "new"), first.await())
        assertEquals(listOf("old", "new"), second.await())
        assertEquals("new", cache.current(key))
        assertEquals(2, reads)
    }
}
