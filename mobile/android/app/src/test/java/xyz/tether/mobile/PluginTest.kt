package xyz.tether.mobile

import androidx.compose.ui.text.input.TextFieldValue
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class PluginTest {
    private fun obj(json: String) = WireJson.parseToJsonElement(json).jsonObject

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
}
