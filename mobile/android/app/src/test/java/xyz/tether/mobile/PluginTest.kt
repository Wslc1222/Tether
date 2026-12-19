package xyz.tether.mobile

import androidx.compose.ui.text.input.TextFieldValue
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class PluginTest {
    private fun obj(json: String) = WireJson.parseToJsonElement(json).jsonObject

    @Test fun ownerContextMatchesToolsAndExpiresWithoutBorrowingCommandFocus() {
        val owner = WireJson.decodeFromString<PluginSummary>("""{
            "id":"owner","enabled":true,"slots":["main_view"],
            "entries":{"rail":{"target":"main_view","context_actions":true}},
            "view_context":{"view":"plugin:owner","workspace_id":"w","session_id":"s","runner_ids":["local"]}
        }""")
        val tool = PluginSummary("tool", enabled = true, slots = listOf("popover"),
            entries = obj("""{"header_actions":[
                {"id":"details","requires":["workspace","session","runners"]},
                {"id":"files","requires":["workspace"]}
            ]}"""))
        val command = setOf("workspace","session","runners")
        var state = SessionState(plugins = listOf(owner,tool))
        fun actions() = PluginActions(state.plugins.single { it.id == "owner" }, command)
        fun change(focus: PluginViewContext?) {
            state = state.pluginEvent("plugins.changed", PluginEvent(
                id = "owner", change = "view_context", plugin = owner.copy(viewContext = focus)
            ))
        }
        assertEquals(listOf("details","files"), actions().headers(tool).map { it.str("id") })
        assertEquals("details",actions().drawerEntry(tool)?.action?.str("id"))
        change(owner.viewContext?.copy(sessionId = null))
        assertEquals("files",actions().headers(tool).single().str("id"))
        assertEquals("files",actions().drawerEntry(tool)?.action?.str("id"))
        change(PluginViewContext(runnerIds = listOf("local")))
        assertNull(actions().drawerEntry(tool))
        change(null)
        assertTrue(actions().headers(tool).isEmpty())
        assertNull(actions().drawerEntry(tool))
        assertTrue(PluginActions(owner.copy(entries = obj("{}")), command).headers(tool).isEmpty())
        assertEquals("details",PluginActions(null,command).drawerEntry(tool)?.action?.str("id"))
    }

    @Test fun drawerRespectsPrivateAndSystemActionsAndExplicitNavigation() {
        val owner = PluginSummary("owner",enabled = true, slots = listOf("main_view"),
            entries = obj("""{"header_actions":[{"id":"private"}]}"""))
        val system = PluginSummary("tools",enabled = true, entries = obj("""{"header_actions":[
            {"id":"task","requires":["session"]},{"id":"status","placement":"system"}
        ]}"""))
        val command = PluginActions(null)
        assertTrue(command.headers(owner).isEmpty())
        assertEquals(owner,command.drawerEntry(owner)?.plugin)
        assertEquals("private",PluginActions(owner).headers(owner).single().str("id"))
        assertEquals("status",PluginActions(owner).drawerEntry(system)?.action?.str("id"))
        assertNull(command.drawerEntry(system.copy(enabled = false)))
    }

    @Test fun snapshotAndPluginEvents() {
        assertTrue(WireJson.decodeFromString<Snapshot>("{}").plugins.isEmpty())
        val p = """{"id":"sample","name":"示例","enabled":true,"entries":{"rail":{"label":"入口"}},"slots":["main_view"],"future":1}"""
        val snapshot = WireJson.decodeFromString<Snapshot>("""{"plugins":[$p]}""")
        assertEquals("入口",snapshot.plugins.single().rail?.str("label"))
        var state = SessionState()
        fun receive(type: String,fields: String): PluginEvent {
            val frame = WireJson.decodeFromString<AppFrame>(
                """{"type":"event","seq":${if (type == "changed") state.latestSeq + 1 else 0},"event":"plugins.$type","data":{"plugin_id":"sample",$fields}}"""
            ) as AppFrame.Event
            assertTrue(frame.acceptsAfter(state.latestSeq))
            state = SessionReducer.apply(state,frame)
            return frame.payload as PluginEvent
        }
        receive("changed",""""change":"state","plugin":$p""")
        assertEquals(snapshot.plugins,state.plugins)
        receive("view_updated",""""slot":"main_view","root":{"kind":"column","children":[{"kind":"text","key":"a"}]}""")
        receive("view_patched",""""slot":"main_view","key":"a","node":{"kind":"text","value":"完成"}""")
        assertEquals("完成",state.pluginViews.getValue(PluginSlot("sample","main_view")).nodes("children").single().str("value"))
        receive("surface_event",""""kind":"modal","params":{"open":true}""")
        assertTrue(state.pendingSurfaces.single().params.flag("open"))
        assertEquals("webview.message",receive("webview_event",""""event":"webview.message","params":{}""").event)
        assertEquals(1L,state.latestSeq)
        assertFalse(AppFrame.Event(0,"plugins.changed",obj("{}")).acceptsAfter(1))
        assertFalse(AppFrame.Event(1,"core.session_updated",obj("{}")).acceptsAfter(1))
        receive("changed",""""change":"badge","plugin":$p""")
        assertEquals(2L,state.latestSeq)
    }

    @Test fun nestedPatchLeavesDataAndOtherBranchesAlone() {
        val target = """{"kind":"text","key":"target","value":"before"}"""
        val replacement = obj("""{"kind":"text","value":"after"}""")
        val roots = listOf(
            """{"kind":"tabs","tabs":[{"id":"x","children":[$target]}]}""",
            """{"kind":"chat_composer","controls":[{"kind":"question","extra_actions":[$target]}]}""",
            """{"kind":"chat_composer","controls":[{"kind":"approval","extra_actions":[$target]}]}""",
            """{"kind":"chat_composer","footer":$target}""",
            """{"kind":"chat_timeline","empty_state":$target}"""
        ) + listOf("header","items","footer").map { """{"kind":"chat_timeline","$it":[$target]}""" } +
            listOf("leading_actions","trailing_actions").map { """{"kind":"chat_composer","$it":[$target]}""" } +
            listOf("actions","tags").map { """{"kind":"chat_message","$it":[$target]}""" }
        roots.forEach {
            val root = obj("""{"kind":"box","payload":$target,"children":[$it]}""")
            val patched = patchUiNodeByKey(root,"target",replacement)
            assertEquals(obj(target),patched.obj("payload"))
            assertEquals(obj(it.replace(target,replacement.toString())),patched.nodes("children").single())
            assertSame(root,patchUiNodeByKey(root,"missing",replacement))
        }
    }

    @Test fun draftEchoAndRevisionReset() {
        val draft = PluginDraft()
        val rev = JsonPrimitive(1)
        draft.sync("",rev)
        draft.edit(TextFieldValue("a"),true)
        draft.edit(TextFieldValue("ab"),true)
        draft.sync("a",rev)
        assertEquals("ab",draft.field.text)
        draft.sync("",rev)
        draft.edit(TextFieldValue("pending"),false)
        draft.images.add(obj("{}"))
        draft.sync("",rev)
        assertEquals("pending",draft.field.text)
        draft.sync("",JsonPrimitive(2))
        assertTrue(draft.images.isEmpty())
        assertEquals("",draft.field.text)
    }

    @Test fun diffPreservesLinesAndTrailingNewline() {
        assertEquals(listOf(DiffLine(' ',"a"),DiffLine('-',"b"),DiffLine('+',"c"),DiffLine(' ',"d")),
            lineDiff("a\nb\nd","a\nc\nd"))
        assertEquals(listOf(DiffLine('-',"x")),lineDiff("x",""))
        assertEquals(listOf(DiffLine('+',"x")),lineDiff("","x"))
        assertEquals(DiffLine('+',""),lineDiff("abc","abc\n").last())
    }

    @Test fun railAndContextActionsStaySeparateAndSystemEntriesRemainAvailable() {
        val owner = PluginSummary("main", enabled = true, slots = listOf("main_view"),
            entries = obj("""{"rail":{"target":"main_view","context_actions":true}}"""))
        val context = PluginSummary("file", enabled = true,
            entries = obj("""{"header_actions":[{"id":"preview","requires":["workspace"]}]}"""))
        val system = PluginSummary("sys",enabled = true,
            entries = obj("""{"header_actions":[{"id":"prefs","placement":"system","requires":["session"]}]}"""))
        val plugins = listOf(owner, context, system, owner.copy(id = "disabled", enabled = false))
        val actions = PluginActions(owner, setOf("workspace", "session"))
        assertEquals(listOf("main"), railEntries(plugins).map { it.first.id })
        assertEquals(listOf("sys"), sessionListPlugins(plugins, actions, true).map { it.plugin.id })
        assertTrue(actions.headers(context).isEmpty())
        assertEquals("prefs", actions.headers(system).single().str("id"))
        val focused = PluginActions(owner.copy(viewContext = PluginViewContext(workspaceId = "w")))
        assertEquals(listOf("file","sys"),sessionListPlugins(plugins, focused, true).map { it.plugin.id })
    }

    @Test fun sessionTagsNeverBorrowStatusItemsOrAnotherSession() {
        val p = PluginSummary("tags", enabled = true,
            statusItems = JsonArray(listOf(obj("""{"label":"全局"}"""))),
            sessionTags = obj("""{"s":{"label":"任务","action_id":"open"},"t":{"label":"群聊"}}"""))
        val plugins = listOf(p, p.copy(id = "off", enabled = false))
        assertEquals("全局", pluginStatusItems(plugins,null).single().second.str("label"))
        assertEquals("open", pluginStatusItems(plugins,"s").single().second.str("action_id"))
        assertTrue(pluginStatusItems(plugins,"missing").isEmpty())
    }
}
