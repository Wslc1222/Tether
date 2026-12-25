package xyz.tether.mobile

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.text.input.TextFieldValue
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class PluginRegressionTest {
    @Test fun pinsKeepUserOrderAndExplicitEmptyAcrossHostRefresh() {
        val p = PluginSummary("one", enabled = true, slots = listOf("main_view"),
            entries = WireJson.decodeFromString("""{"rail":{"target":"main_view"}}"""))
        val plugins = listOf(p, p.copy(id = "two"))
        assertEquals(listOf("one"), resolvedPins(decodePins(null), plugins))
        assertEquals(emptyList<String>(), resolvedPins(decodePins(""), plugins))
        val saved = decodePins(encodePins(listOf("two", "one", "extra")))
        assertEquals(listOf("two", "one"), resolvedPins(saved, plugins))
        assertEquals(listOf("one"), resolvedPins(saved, listOf(p, plugins.last().copy(enabled = false))))
    }

    private fun obj(json: String) = WireJson.parseToJsonElement(json).jsonObject

    @Test fun explicitBorderOverridesCardAndLaneDefaults() {
        for (node in listOf(obj("""{"kind":"card"}"""), obj("""{"kind":"box","surface":"surface"}"""),
            obj("""{"kind":"box","surface":"lane"}"""))) {
            assertTrue(node.pluginBorder)
            assertFalse(node.merge { put("border", false) }.pluginBorder)
        }
        assertFalse(obj("""{"kind":"box"}""").pluginBorder)
        assertTrue(obj("""{"kind":"box","border":true}""").pluginBorder)
    }

    @Test fun tabStripFadesOnlyWhileMoreTopicsRemainToTheRight() {
        assertEquals(30.dp, tabStripFadeWidth(isStrip = true, count = 3, canScrollForward = true))
        assertEquals(30.dp, tabStripFadeWidth(isStrip = true, count = 2, canScrollForward = true))
        assertEquals(0.dp, tabStripFadeWidth(isStrip = true, count = 3, canScrollForward = false))
        // 从多话题切回单话题时，即使滚动状态尚未刷新，也不能遮住弹性标题。
        assertEquals(0.dp, tabStripFadeWidth(isStrip = true, count = 1, canScrollForward = true))
        assertEquals(0.dp, tabStripFadeWidth(isStrip = false, count = 3, canScrollForward = true))
    }

    @Test fun topicCloseIconStaysClearOfFadeAndNextGlyphStartsInOpaqueTail() {
        val viewport = 215.dp
        val fade = tabStripFadeWidth(true, 2, true)
        val firstTab = tabStripItemMaxWidth(viewport, closable = true)
        assertTrue(firstTab - 8.dp <= viewport - fade)
        assertTrue(firstTab + 10.dp + 6.dp >= viewport - fade * 0.2f)
        assertEquals(0.dp, tabStripItemMaxWidth(12.dp, closable = true))
    }

    @Test fun nestedPluginScrollsAlwaysUseBoundedViewports() {
        // JVM 单测无法挂载 Compose 窗口，检查嵌套节点没有绕过统一的宽度约束。
        val app = generateSequence(java.io.File("").absoluteFile) { it.parentFile }
            .first { it.resolve("mobile/android/app").isDirectory }.resolve("mobile/android/app")
        val renderers = app.resolve("src/main/java/xyz/tether/mobile").listFiles()!!.filter {
            it.name in setOf("PluginRenderer.kt", "PluginInputs.kt", "PluginDiffEditor.kt", "PluginChatKit.kt")
        }
        assertEquals(4, renderers.size)
        val source = renderers.joinToString("\n") { it.readText() }.filterNot { it.isWhitespace() }
        assertEquals(1, Regex("""\.horizontalScroll\(""").findAll(source).count())
        assertFalse(source.contains("screenWidthDp"))
        assertTrue(source.contains("widthIn(max=pluginViewportWidth(LocalSlotMaxWidth.current)).horizontalScroll("))
        assertEquals(320.dp, pluginViewportWidth(320.dp))
        assertEquals(872.dp, pluginViewportWidth(872.dp))
        assertTrue(pluginViewportWidth(Dp.Unspecified).value.isFinite())
        assertTrue(pluginViewportWidth(Dp.Infinity).value.isFinite())
    }

    @Test fun diffNumbersAdvanceOnlyOnTheSideContainingTheLine() {
        val lines = numberedDiff("a\nb\nc", "a\nx\ny\nc")
        assertEquals(listOf(1, 2, null, null, 3), lines.map { it.before })
        assertEquals(listOf(1, null, 2, 3, 4), lines.map { it.after })
    }

    @Test fun surfacesBeforeFirstMountAreOrderedAndDoNotAdvanceFeed() {
        var state = SessionState(latestSeq = 32)
        for (kind in listOf("right_panel","command_tab","popover","modal","dialog")) {
            state = SessionReducer.apply(state,AppFrame.Event(0,"plugins.surface_event",
                obj("""{"plugin_id":"board","kind":"$kind","params":{"open":true}}""")))
        }
        assertTrue(state.pluginViews.isEmpty())
        assertEquals(32L,state.latestSeq)
        assertEquals(listOf("right_panel","command_tab","popover","modal","dialog"),state.pendingSurfaces.map { it.kind })
    }

    @Test fun quickAddSendsOneValueOnlyOnConfirmation() {
        val node = obj("""{"kind":"input","action_id":"quick_add","key":"quick","emit_on_change":true}""")
        val draft = mutableMapOf<String,PluginDraft>().activeDraft("quick",node)
        val actions = listOf("a","ab","abc").mapNotNull { draft.change(TextFieldValue(it),node) } + draft.submit(node)
        assertEquals(listOf(obj("""{"value":"abc"}""")),actions)
    }

    @Test fun textareaSearchEmitsWhileTypingAndComposerCanSuppressChanges() {
        val draft = PluginDraft()
        val search = obj("""{"kind":"textarea","submit_on_enter":true}""")
        assertEquals(obj("""{"value":"src"}"""),draft.change(TextFieldValue("src"),search))
        val composer = search.merge { put("emit_on_change",false) }
        assertNull(draft.change(TextFieldValue("draft"),composer))
        assertEquals(obj("""{"value":"draft","trigger":"submit"}"""),draft.submit(composer))
    }

    private fun spec(rev: Int,mode: String,modified: String,slot: String = "right_panel") = obj(
        """{"key":"editor","revision":$rev,"path":"a.txt","sync_mode":"$mode","modified":"$modified",
        "payload":{"doc_id":22,"slot":"$slot","dirty":false},"change_action_id":"changed"}"""
    )

    @Test fun diffCursorUsesActiveEndAndCountsUnicodeScalarsAcrossLines() {
        val text = "首行\r\n🙂e\u0301中\n"
        val initial = spec(1, "auto", "").merge {
            put("modified", text)
            putJsonObject("payload") { put("line", 99); put("column", 99) }
        }
        val doc = PluginDocument(initial)
        val afterEmoji = text.indexOf('e')
        val selection = TextFieldValue(text, TextRange(text.length, afterEmoji))
        val moved = doc.edit(selection)!!
        assertFalse(moved.flag("dirty"))
        assertEquals(2, moved.num("line"))
        assertEquals(2, moved.num("column"))
        assertNull(doc.edit(selection.copy(selection = TextRange(afterEmoji))))
        assertNull(doc.edit(doc.field.copy(composition = TextRange(0, 1))))
        val end = doc.edit(TextFieldValue(text, TextRange(text.length)))!!
        assertEquals(3, end.num("line"))
        assertEquals(1, end.num("column"))
        val edited = doc.edit(TextFieldValue(text.dropLast(1), TextRange(text.length - 1)))!!
        assertTrue(edited.flag("dirty"))
        assertEquals(2, edited.num("line"))
        assertEquals(5, edited.num("column"))
        val ack = initial.merge { put("sync_mode", "save_ack"); put("revision", 2); put("modified", doc.field.text) }
        val saved = doc.sync(ack)!!
        assertFalse(saved.flag("dirty"))
        assertEquals(2, saved.num("line"))
        assertEquals(5, saved.num("column"))
        assertNull(doc.sync(ack))
    }

    @Test fun diffEditsAtSameOffsetOnlyReportChangedCoordinatesOrDirtyState() {
        val doc = PluginDocument(spec(1, "auto", "abc"))
        assertFalse(doc.edit(TextFieldValue("abc", TextRange(3)))!!.flag("dirty"))
        assertTrue(doc.edit(TextFieldValue("xyz", TextRange(3)))!!.flag("dirty"))
        assertNull(doc.edit(TextFieldValue("xyw", TextRange(3))))
        val moved = doc.edit(TextFieldValue("\n🙂", TextRange(3)))!!
        assertEquals(2, moved.num("line"))
        assertEquals(2, moved.num("column"))
        val reset = doc.sync(spec(2, "reset", "abc"))!!
        assertFalse(reset.flag("dirty"))
        assertEquals(1, reset.num("line"))
        assertEquals(1, reset.num("column"))
        assertNull(doc.edit(doc.field))
    }

    @Test fun savingDoesNotLoseTypingAndConflictUsesLatestSharedText() {
        val editors = PluginEditors()
        val panel = editors.document("p",spec(1,"auto","base"))
        assertTrue(panel.edit(TextFieldValue("saved"))!!.flag("dirty"))
        val tabSpec = spec(1,"auto","base","command_tab")
        val tab = editors.document("p",tabSpec)
        assertSame(panel,tab)
        assertNull(tab.sync(tabSpec))
        val edited = TextFieldValue("saved+",TextRange(2))
        assertEquals(3, tab.edit(edited)!!.num("column"))
        val ack = spec(2,"save_ack","saved","command_tab")
        assertEquals(obj("""{"doc_id":22,"path":"a.txt","slot":"command_tab","revision":2,"dirty":true,"line":1,"column":3}"""),tab.sync(ack))
        assertEquals(edited,tab.field)
        assertNull(tab.sync(ack))
        assertNull(panel.sync(spec(1,"reset","old")))
        assertEquals("command_tab",panel.payload().str("slot"))
        panel.edit(TextFieldValue("after conflict"))
        assertEquals("after conflict",editors.collectInputs("p",listOf("editor"),emptyMap(),mapOf("editor" to panel)).str("editor"))
        assertNotSame(panel,editors.document("other",tabSpec))
    }

    @Test fun diffButtonsUseLiveTextAndDiscardToTheAcknowledgedRevision() {
        val editors = PluginEditors()
        val initial = spec(1, "auto", "A").merge { put("save_action_id", "save-file") }
        val doc = editors.document("diff", initial)
        val events = mutableListOf<Pair<String, JsonElement?>>()
        val send: (String, JsonElement?) -> Unit = { action, payload -> events.add(action to payload) }
        assertNull(editors.findDocument("other", "editor"))
        doc.edit(TextFieldValue("B"))
        editors.findDocument("diff", "editor")!!.command("save", send)
        assertEquals("save-file", events.single().first)
        assertEquals(doc.payload().merge { put("content", "B") }, events.single().second)
        assertTrue(doc.dirty)
        doc.edit(TextFieldValue("C\n🙂", TextRange(4)))
        doc.sync(spec(2, "save_ack", "B"))
        doc.command("discard", send)
        assertEquals("B", doc.field.text)
        assertFalse(doc.dirty)
        assertEquals("changed", events.last().first)
        assertEquals(doc.payload().merge { put("dirty", false); put("line", 1); put("column", 1) }, events.last().second)
        doc.edit(TextFieldValue("D"))
        doc.sync(initial.merge { put("revision", 2); put("read_only", true) })
        doc.command("save", send)
        doc.command("discard", send)
        assertEquals("D", doc.field.text)
        assertEquals(2, events.size)
    }

    @Test fun cleanAckReportsNewRevisionAndResetDiscardsWork() {
        val doc = PluginDocument(spec(1,"auto","A"))
        doc.edit(TextFieldValue("B"))
        val ack = doc.sync(spec(2,"save_ack","B"))!!
        assertEquals(JsonPrimitive(false),ack["dirty"])
        assertEquals(2,ack.num("revision"))
        doc.edit(TextFieldValue("C"))
        doc.sync(spec(3,"reset","B"))
        assertFalse(doc.dirty)
        assertEquals("B",doc.field.text)
        doc.edit(TextFieldValue("D"))
        doc.sync(spec(4,"auto","E"))
        assertEquals("E",doc.field.text)
        assertFalse(doc.dirty)
    }

    @Test fun dialogValidatesRequiredFieldsAndFiniteNumbers() {
        val form = PluginForm(obj("""{"request_id":"r","dialog":{"title":"编辑","fields":[
            {"key":"name","label":"名称","kind":"multiline","required":true},
            {"key":"n","label":"次数","kind":"number"},
            {"key":"ok","kind":"boolean"},{"key":"w","kind":"workspace","default":"ws"}]}}"""))
        form.values["name"] = JsonPrimitive("  ")
        assertNull(form.response(true))
        form.values["name"] = JsonPrimitive("demo")
        for (bad in listOf("NaN","Infinity","invalid")) {
            form.values["n"] = JsonPrimitive(bad)
            assertNull(form.response(true))
        }
        form.values["n"] = JsonPrimitive("2.5")
        assertEquals(obj("""{"request_id":"r","submitted":true,"values":{"name":"demo","n":2.5,"ok":false,"w":"ws"}}"""),
            form.response(true))
        assertEquals(obj("""{"request_id":"r","submitted":false,"values":{}}"""),form.response(false))
    }

    @Test fun confirmationDialogHasEmptyValues() {
        val form = PluginForm(obj("""{"request_id":"remove","dialog":{"title":"删除？"}}"""))
        assertEquals(obj("""{"request_id":"remove","submitted":true,"values":{}}"""),form.response(true))
    }

    @Test fun completionsReplaceWholeWordWithoutDuplicateWhitespace() {
        assertEquals(TextFieldValue("@alice ",TextRange(7)),completionText(TextFieldValue("@a",TextRange(2)),"@alice"))
        assertEquals(TextFieldValue("x @bob tail",TextRange(7)),
            completionText(TextFieldValue("x @old tail",TextRange(4)),"@bob"))
        assertEquals("/run\nnext",completionText(TextFieldValue("/r\nnext",TextRange(2)),"/run").text)
    }

    @Test fun tabRequiresExplicitActiveIdAndKeepsItemPayload() {
        val item = obj("""{"id":"t","payload":{"id":"old","group":"g"}}""")
        assertFalse(obj("""{"kind":"tab_strip"}""").activeTab(item))
        assertTrue(obj("""{"active_id":"t"}""").activeTab(item))
        assertEquals(obj("""{"id":"t","group":"g"}"""),item.tabPayload())
        assertEquals("↵",obj("""{"kind":"kbd","keys":"↵"}""").keyCaption())
    }

    @Test fun moveIsRestrictedToSameSlotAndType() {
        val slot = PluginSlot("p","main_view")
        val drag = PluginDrag(slot,obj("""{"drag_type":"task","drag_payload":{"id":7}}"""))
        val target = obj("""{"drop_accept":"task","drop_action_id":"move","drop_payload":{"before":9}}""")
        assertNull(drag.drop(slot.copy(id="other"),target))
        assertNull(drag.drop(slot.copy(slot="modal"),target))
        assertNull(drag.drop(slot,target.merge { put("drop_accept","other") }))
        assertEquals(obj("""{"drag":{"id":7},"drop":{"before":9}}"""),drag.drop(slot,target))
        assertEquals(JsonNull,drag.drop(slot,JsonObject(target - "drop_payload"))!!["drop"])
    }

    @Test fun distinctWebOriginsAndAndroidAppearance() {
        val origin = pluginOrigin("a_b")
        assertTrue(origin.matches(Regex("https://[0-9a-f]{48}\\.tether-plugin\\.local/")))
        assertNotEquals(origin,pluginOrigin("a-b"))
        assertNotEquals(origin,pluginOrigin("A_B"))
        val init = obj("""{"app":{"theme":"dark","active_view":"x"},"plugin_id":"p"}""")
        val theme = obj("""{"theme":"light","motion_mode":"crisp","reduce_motion":true,"css":"..."}""")
        assertEquals(obj("""{"app":{"theme":"light","motion_mode":"crisp","reduce_motion":true,"active_view":"x"},"plugin_id":"p"}"""),
            init.androidTheme(theme))
    }

    @Test fun inputActionChangesInvalidatePriorMemberDraft() {
        val drafts = mutableMapOf<String,PluginDraft>()
        val a = obj("""{"kind":"input","action_id":"name:1"}""")
        val b = obj("""{"kind":"input","action_id":"name:2"}""")
        val first = drafts.activeDraft("name",a)
        first.change(TextFieldValue("old"),a)
        assertSame(first,drafts.activeDraft("name",a))
        assertEquals("",drafts.activeDraft("name",b).field.text)
    }

    @Test fun unrelatedUpdatesKeepJumpUntilMatchingTimelineIsReplaced() {
        val event = PluginEvent("p",slot = "main_view",
            node = obj("""{"kind":"chat_timeline","key":"other","anchor_key":"a","items":[]}"""))
        assertFalse(event.invalidatesJump("chat","a","m"))
        assertFalse(event.copy(node = obj("""{"kind":"chat_message","key":"m"}""")).invalidatesJump("chat","a","m"))
        val timeline = obj("""{"kind":"chat_timeline","key":"chat","anchor_key":"a","items":[{"key":"m"}]}""")
        assertFalse(event.copy(root = timeline).invalidatesJump("chat","a","m"))
        assertTrue(event.copy(root = timeline).invalidatesJump("chat","a","absent"))
        assertTrue(event.copy(node = timeline.merge {
            put("minimap",JsonArray(listOf(obj("""{"id":"m","loaded":false}"""))))
        }).invalidatesJump("chat","a","m"))
    }

    private fun workspaceDiffToolbar() = obj("""{
            "kind":"row","gap":"xs","align":"center","wrap":false,"children":[
                {"kind":"box","grow":true,"children":[{"kind":"text","value":"Tether","truncate":true}]},
                {"kind":"box","fit_content":true,"max_width":160,"children":[{"kind":"badge","label":"main"}]},
                {"kind":"text","value":"+24"},{"kind":"text","value":"-6"},
                {"kind":"button","action_id":"diff.mode","icon":"columns-2","icon_only":true},
                {"kind":"button","action_id":"diff.wrap","icon":"wrap-text","icon_only":false,"label":"软换行"},
                {"kind":"button","action_id":"diff.refresh","icon":"refresh-cw","icon_only":true},
                {"kind":"button","action_id":"diff.reveal","icon":"folder-open","icon_only":true},
                {"kind":"button","action_id":"diff.open","icon":"external-link","icon_only":true},
                {"kind":"button","action_id":"diff.panel","icon":"panel-right","icon_only":true}
            ]}""")

    @Test fun workspaceDiffToolbarScrollsWithBoundedTitleAndAllSixActions() {
        val row = workspaceDiffToolbar()
        val children = row.nodes("children")
        for (panel in listOf(320, 360, 412)) {
            val viewport = (panel - 24).dp // Panel 左右各 12dp 内边距
            val limit = requireNotNull(scrollingToolbarGrowLimit(viewport, row.str("kind"), row.flag("wrap"), children))
            assertTrue(limit.value.isFinite() && limit > 0.dp && limit < viewport)
            assertTrue(limit + 48.dp * 6 + 8.dp * 6 > viewport)
        }
        assertNull(scrollingToolbarGrowLimit(360.dp, "row", true, children))
        assertNull(scrollingToolbarGrowLimit(896.dp, "row", false, children))
    }

    @Test fun workspaceDiffSplitToolbarUsesMeasuredPaneAtMediumAndExpandedBoundaries() {
        val row = workspaceDiffToolbar()
        val children = row.nodes("children")
        val buttons = children.filter { it.str("kind") == "button" }
        assertEquals(6, buttons.size)
        val controls = 48.dp * buttons.size + 8.dp * (children.size - 1)
        for ((window, expectedSlot, expectedPane) in listOf(
            Triple(696, 600, 332),
            Triple(720, 624, 356),
            Triple(768, 672, 404),
            Triple(984, 600, 332),
        )) {
            val slot = computePaneLayout(window.dp).mainWidth - 24.dp
            assertEquals(expectedSlot.dp, slot)
            // 双栏两侧各 6dp 内边距、240dp 文件栏、分隔符两侧各 8dp 间距。
            val pane = slot - 12.dp - 240.dp - 16.dp
            assertEquals(expectedPane.dp, pane)
            assertNull(scrollingToolbarGrowLimit(slot, row.str("kind"), row.flag("wrap"), children))
            for (measured in listOf(pane, pane - 1.dp)) {
                val viewport = pluginViewportWidth(slot, measured)
                assertEquals(measured, viewport)
                val limit = requireNotNull(scrollingToolbarGrowLimit(viewport, row.str("kind"), row.flag("wrap"), children))
                assertTrue(limit.value.isFinite() && limit > 0.dp && limit <= viewport * 0.5f)
                assertTrue(controls + limit > viewport)
                // 水平滚动内部再遇到无界约束时仍使用右栏宽，而非回退到整页。
                assertEquals(measured, pluginViewportWidth(viewport, Dp.Infinity))
            }
        }
    }

    @Test fun timelineDirectoryFollowsTheCurrentTopicAndDetachesWithItsSlot() {
        val directory = TimelineDirectory()
        assertNull(directory.current)
        val jumps = mutableListOf<String>()
        val detachOld = directory.attach("old", listOf(obj("""{"id":"old-message"}"""))) { jumps += "old" }
        val entries = listOf(obj("""{"id":"earlier","loaded":false,"on_jump_unloaded_action_id":"load"}"""),
            obj("""{"id":"current","preview":"当前内容"}"""))
        val detachCurrent = directory.attach("new", entries) { jumps += it.str("id") }
        detachOld()
        val menu = requireNotNull(directory.current)
        assertEquals("new", menu.anchor)
        assertEquals("load", menu.entries.first().str("on_jump_unloaded_action_id"))
        menu.entries.forEach(menu.select)
        assertEquals(listOf("earlier", "current"), jumps)
        detachCurrent()
        assertNull(directory.current)
    }

    @Test fun floatingChatLayoutMatchesOnlyVisibleVerticalChatContainers() {
        val timeline = """{"kind":"chat_timeline","key":"t"}"""
        val composer = """{"kind":"chat_composer","key":"c"}"""
        assertTrue(obj("""{"kind":"column","children":[$timeline,$composer]}""").hasFloatingChatLayout())
        assertTrue(obj("""{"kind":"box","children":[$timeline,$composer]}""").hasFloatingChatLayout())
        assertTrue(obj("""{"kind":"box","direction":"column","children":[$timeline,$composer]}""").hasFloatingChatLayout())
        assertTrue(obj("""{"kind":"box","direction":"vertical","children":[{"kind":"text","value":"banner"},$timeline,$composer]}""").hasFloatingChatLayout())

        // 缺少时间线或输入框时不启用叠层布局。
        assertFalse(obj("""{"kind":"column","children":[$composer]}""").hasFloatingChatLayout())
        assertFalse(obj("""{"kind":"column","children":[$timeline]}""").hasFloatingChatLayout())

        // 横向容器或非垂直聊天根容器保持原有布局。
        assertFalse(obj("""{"kind":"row","children":[$timeline,$composer]}""").hasFloatingChatLayout())
        assertFalse(obj("""{"kind":"column","direction":"row","children":[$timeline,$composer]}""").hasFloatingChatLayout())
        assertFalse(obj("""{"kind":"box","direction":"horizontal","children":[$timeline,$composer]}""").hasFloatingChatLayout())
        assertFalse(obj("""{"kind":"box","direction":"row","children":[$timeline,$composer]}""").hasFloatingChatLayout())
        assertFalse(obj("""{"kind":"card","children":[$timeline,$composer]}""").hasFloatingChatLayout())
        assertFalse(obj("""{"kind":"scroll","children":[$timeline,$composer]}""").hasFloatingChatLayout())

        // 隐藏节点或嵌套非直接子节点不触发叠层布局。
        assertFalse(obj("""{"kind":"column","visible":false,"children":[$timeline,$composer]}""").hasFloatingChatLayout())
        assertFalse(obj("""{"kind":"column","children":[{"kind":"chat_timeline","visible":false},$composer]}""").hasFloatingChatLayout())
        assertFalse(obj("""{"kind":"column","children":[$timeline,{"kind":"chat_composer","visible":false}]}""").hasFloatingChatLayout())
        assertFalse(obj("""{"kind":"column","children":[{"kind":"box","children":[$timeline]},$composer]}""").hasFloatingChatLayout())
    }

    @Test fun floatingComposerBottomPaddingTracksDockVisibility() {
        assertEquals(2.dp, pluginComposerBottomPadding(FloatingDockHeight))
        assertEquals(2.dp, pluginComposerBottomPadding(DockHandleHeight))
        assertEquals(8.dp, pluginComposerBottomPadding(0.dp))
    }

    @Test fun pluginSlotDockInsetAppliesToNonHeaderSlots() {
        assertEquals(0.dp, pluginSlotDockInset("main_header", FloatingDockHeight))
        assertEquals(FloatingDockHeight, pluginSlotDockInset("main_view", FloatingDockHeight))
        assertEquals(FloatingDockHeight, pluginSlotDockInset("command_tab", FloatingDockHeight))
        assertEquals(FloatingDockHeight, pluginSlotDockInset("right_panel", FloatingDockHeight))
        assertEquals(DockHandleHeight, pluginSlotDockInset("command_tab", DockHandleHeight))
        assertEquals(0.dp, pluginSlotDockInset("main_view", 0.dp))
    }

    @Test fun pluginComposerHeightBudgetProtectsMainCardAcrossViewportHeights() {
        // 正常竖屏：取屏幕 60% 上限，辅助区按 55% 封顶且为主输入卡保留充足空间。
        val portrait = pluginComposerHeightBudget(availableHeight = 760.dp, screenHeight = 840.dp)
        assertEquals(504f, portrait.maxHeight.value, 0.01f)
        assertEquals(portrait.maxHeight.value * .55f, portrait.auxMaxHeight.value, 0.01f)
        assertTrue(portrait.maxHeight - portrait.auxMaxHeight >= 112.dp)

        // 320dp 矮横屏（键盘弹起后可用高度 180dp）：为主输入卡保底 112dp。
        val landscape = pluginComposerHeightBudget(availableHeight = 180.dp, screenHeight = 320.dp)
        assertEquals(180f, landscape.maxHeight.value, 0.01f)
        assertEquals(68f, landscape.auxMaxHeight.value, 0.01f)
        assertEquals(112f, (landscape.maxHeight - landscape.auxMaxHeight).value, 0.01f)

        // 极小可用高度：辅助区归零，全部预算留给主输入卡。
        val tiny = pluginComposerHeightBudget(availableHeight = 96.dp, screenHeight = 320.dp)
        assertEquals(96f, tiny.maxHeight.value, 0.01f)
        assertEquals(0f, tiny.auxMaxHeight.value, 0.01f)
    }
}
