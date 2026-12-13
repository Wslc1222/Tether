package xyz.tether.mobile

import androidx.compose.ui.text.input.TextFieldValue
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
            {"key":"b","kind":"brain","default":false},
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
        assertEquals(PluginDestination.Settings,route("""{"view":"settings"}"""))
    }

    @Test fun backgroundCommandTabKeepsMetadataAndCanBeRefocused() {
        val windows = PluginWindows()
        val tab = PluginSlot("p","command_tab")
        val other = PluginSlot("other","command_tab")
        windows.show(other)
        val params = obj("""{"open":true,"focus":false,"title":"文件","icon":"file-diff","badge":"2","badge_tone":"warning"}""")
        windows.update(tab,params)
        assertEquals(listOf(other),windows.sheets)
        assertEquals(params,windows.params[tab])
        windows.update(tab,obj("""{"open":true,"focus":false,"badge":"3"}"""))
        windows.show(tab)
        assertEquals(listOf(tab),windows.sheets)
        assertEquals("文件",windows.params.getValue(tab).str("title"))
        assertEquals("3",windows.params.getValue(tab).str("badge"))
        windows.update(tab,obj("""{"open":false}"""))
        assertFalse(tab in windows.params)
        assertTrue(other in windows.params)
        assertTrue(windows.sheets.isEmpty())
    }
}
