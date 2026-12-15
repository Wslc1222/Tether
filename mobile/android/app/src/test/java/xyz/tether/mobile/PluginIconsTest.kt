package xyz.tether.mobile

import java.io.File
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class PluginIconsTest {
    private val root = generateSequence(File("").absoluteFile) { it.parentFile }
        .first { it.resolve("crates/tether-app/src/icons.rs").isFile }

    @Test
    fun onlyRecognizedIconsCanReplaceLabels() {
        assertTrue(hasPluginIcon("blocks"))
        assertTrue(hasPluginIcon("edit"))
        assertFalse(hasPluginIcon("future-icon"))
        assertFalse(hasPluginIcon(""))
        assertFalse(hasPluginIcon(null))
    }

    @Test
    fun desktopAndBundledPluginIconsResolveToVectors() {
        val desktop = root.resolve("crates/tether-app/src/icons.rs").readText()
            .substringAfter("declare_icons!(").substringBefore(");")
        val names = Regex("""\b[A-Z][A-Za-z0-9]+""").findAll(desktop).map {
            it.value.replace(Regex("""(?<=[a-z])(?=[A-Z0-9])"""), "-").lowercase()
        }.toMutableSet()
        assertTrue(names.containsAll(listOf("arrow-left", "panel-left-close", "square-terminal")))
        val literal = Regex("""(?:\bicon\s*=\s*|"icon"\s*:\s*|"kind":\s*"icon",\s*"name":\s*|\bbutton\("[^"]+",\s*)"([a-z0-9-]+)"""")
        val sources = root.resolve("plugins").walkTopDown().onEnter { it.name != "tests" }
            .filter { it.name == "plugin.toml" || it.extension == "py" } + root.resolve("mobile/bridge/src/ui.rs")
        for (source in sources) literal.findAll(source.readText()).forEach { names.add(it.groupValues[1]) }
        // 动态选择的图标和旧名称也属于远程宿主的兼容范围。
        names += listOf("trash-2", "folder-closed", "clock", "pencil", "square", "search", "chevron-left",
            "message-square", "diff", "activity", "list-checks", "trash", "delete", "edit", "send", "add",
            "check-square", "x", "stop", "play", "pause", "settings-2", "more-horizontal", "more-vertical", "globe", "dot")
        val fallback = pluginVector(null)
        assertSame(fallback, pluginVector("unknown-plugin-icon"))
        assertSame(fallback, pluginVector("blocks"))
        assertTrue(fallback.root.size > 0)
        for (name in names - "blocks") {
            val icon = pluginVector(name)
            assertNotSame(name, fallback, icon)
            assertTrue(name, icon.root.size > 0)
        }
    }
}
