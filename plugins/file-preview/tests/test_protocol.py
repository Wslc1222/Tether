from __future__ import annotations

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

BASE = Path(__file__).resolve().parents[1]


class ProtocolTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(dir=BASE)
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)/"A"
        self.other = Path(temp.name)/"B"
        self.root.mkdir()
        self.other.mkdir()
        self.a = self.root/"a.py"
        self.b = self.root/"b.md"
        self.a.write_text("old")
        self.b.write_text("# B")
        self.proc = subprocess.Popen([sys.executable, "-B", "main.py"], cwd=BASE, text=True,
                                     stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE)
        self.addCleanup(self.stop)
        self.event("host.init",app={"active_workspace_id":"one"},settings={"default_open_slot":"right_panel"},
                   snapshot={"workspaces":[dict(id="one",path=str(self.root)),
                                           dict(id="two",path=str(self.other))]})
        request = self.read("app.get_focus_context")
        self.assertEqual(request["params"], {})
        self.send(id=request["id"], ok=True, result=dict(view="command", workspace_id="one",
                                                       session_id="a", runner_ids=[]))

    def stop(self):
        self.event("host.shutdown")
        out, err = self.proc.communicate(timeout=5)
        self.assertEqual(self.proc.returncode,0,err)

    def send(self, **frame):
        self.proc.stdin.write(json.dumps(frame)+"\n")
        self.proc.stdin.flush()

    def event(self, event, **params):
        self.send(event=event,params=params)

    def web(self, action, **params):
        self.event("webview.message",payload=dict(type=action,**params))

    def read(self, method=None):
        frame = json.loads(self.proc.stdout.readline())
        if method:
            self.assertEqual(frame.get("method"),method,frame)
        return frame

    def payload(self, kind="state"):
        payload = self.read("webview.post_message")["params"]["payload"]
        self.assertEqual(payload["type"],kind,payload)
        return payload

    def opening(self,path,handled=True,**params):
        self.send(id="open",method="ui.open_file",params=dict(path=str(path),anchor="L2-L4",**params))
        self.assertEqual(self.read(),dict(id="open",ok=True,result=dict(handled=handled)))

    def test_consecutive_files_reuse_visible_panel_and_one_toggle_closes_it(self):
        context = dict(view="command", workspace_id="one")
        self.opening(self.a, context=context, presentation="panel")
        self.assertEqual(self.read("ui.set_right_panel")["params"], {"open": True})
        self.event("ui.slot_state", slot="right_panel", visible=True)
        self.web("ready")
        self.assertEqual(self.payload()["document"]["path"], str(self.a))
        self.opening(self.b, context=context, presentation="panel")
        # 紧跟文档状态，不能二次请求右栏，也不能将同插件叠为检视器。
        self.assertEqual(self.payload()["document"]["path"], str(self.b))
        self.opening(self.a, context=context, presentation="inspector")
        self.assertEqual(self.payload()["slot"], "right_panel")
        self.event("ui.action", action_id="toggle_preview")
        ask = self.read("app.get_state")
        self.send(id=ask["id"], ok=True, result={
            "right_panel": {"open": True, "plugin_id": "file-preview"},
            "command_tabs": [{"plugin_id": "file-preview", "active": False}],
        })
        self.assertEqual(self.read("ui.set_right_panel")["params"], {"open": False})
        self.event("ui.slot_state", slot="right_panel", visible=False)
        self.opening(self.b, context=context, presentation="panel")
        self.assertEqual(self.read("ui.set_right_panel")["params"], {"open": True})
        self.assertEqual(self.payload()["document"]["path"], str(self.b))

    def test_command_panel_hint_respects_tab_preference_and_existing_slot(self):
        self.event("settings.updated", settings={"default_open_slot": "command_tab"})
        context = dict(view="command", workspace_id="one")
        self.opening(self.a, context=context, presentation="panel")
        self.assertTrue(self.read("ui.set_command_tab")["params"]["focus"])
        self.event("ui.slot_state", slot="command_tab", visible=True)
        self.web("ready")
        self.assertFalse(self.read("ui.set_command_tab")["params"]["focus"])
        self.assertEqual(self.payload()["slot"], "command_tab")
        self.opening(self.b, context=context, presentation="panel")
        self.assertFalse(self.read("ui.set_command_tab")["params"]["focus"])
        self.assertEqual(self.payload()["document"]["path"], str(self.b))
        self.opening(self.a, context=context, presentation="inspector")
        self.assertEqual(self.read("ui.set_right_panel")["params"], {"open": True, "role": "inspector"})
        self.assertEqual(self.payload()["slot"], "right_panel")

    def test_non_command_panel_hint_overrides_tab_preference(self):
        self.event("settings.updated", settings={"default_open_slot": "command_tab"})
        self.opening(self.a, context=dict(view="plugin:owner", workspace_id="one"), presentation="panel")
        self.assertEqual(self.read("ui.set_right_panel")["params"], {"open": True, "role": "inspector"})

    def test_explicit_empty_source_forces_read_only_even_on_existing_command_tab(self):
        self.start_panel(self.a)
        self.assertFalse(self.payload()["document"]["read_only"])
        self.web("draft", path=str(self.a), revision=1, content="keep")
        self.opening(self.a, context=dict(view="command", workspace_id=None, session_id=None),
                     presentation="inspector")
        state = self.payload()
        self.assertIsNone(state["root"])
        self.assertIsNone(state["tabs"][0]["workspace_id"])
        self.assertTrue(state["document"]["read_only"])
        self.assertEqual(state["draft"], "keep")
        self.web("browse", id=12, query="a")
        self.assertIn("error", self.payload("tree"))
        self.web("save", path=str(self.a), revision=1, content="blocked")
        self.assertFalse(self.payload("save.result")["ok"])
        self.assertEqual(self.a.read_text(), "old")

    def test_source_workspace_is_independent_of_focus_and_preserves_draft(self):
        other = self.other/"a.py"
        other.write_text("other")
        group = dict(view="plugin:agent-group", workspace_id="two", session_id="b")
        self.opening(other, context=group, presentation="inspector")
        self.assertEqual(self.read("ui.set_right_panel")["params"]["role"], "inspector")
        self.web("ready")
        state = self.payload()
        self.assertEqual(state["root"], str(self.other))
        self.assertFalse(state["document"]["read_only"])
        self.event("app.focus_changed", **group)
        self.event("app.changed", app={"active_workspace_id": "one"})
        self.web("browse", id=1, query="a")
        self.assertEqual([i["path"] for i in self.payload("tree")["items"]], [str(other)])
        self.web("draft", path=str(other), revision=1, content="draft B")
        self.event("app.focus_changed", view="command", workspace_id="one")
        self.assertEqual(self.payload("workspace")["root"], str(self.root))
        self.web("open", path=str(self.a))
        state = self.payload()
        self.assertEqual([t["workspace_id"] for t in state["tabs"]], ["two", "one"])
        self.web("select", path=str(other))
        restored = self.payload()
        self.assertEqual(restored["draft"], "draft B")
        self.assertEqual(restored["root"], str(self.other))
        self.assertFalse(restored["document"]["read_only"])
        self.event("app.focus_changed", view="settings", workspace_id=None)
        self.assertIsNone(self.payload("workspace")["root"])
        self.web("save", path=str(other), revision=1, content="draft B")
        self.assertTrue(self.payload("save.result")["ok"])
        self.read("app.toast")
        self.assertIsNone(self.payload()["root"])
        self.assertEqual(other.read_text(), "draft B")
        self.assertEqual(self.a.read_text(), "old")

    def test_removed_background_workspace_and_mismatched_source_cannot_save(self):
        self.start_panel(self.a)
        self.payload()
        self.opening(self.b, context=dict(view="plugin:agent-group", workspace_id="two"))
        self.assertTrue(self.payload()["document"]["read_only"])
        self.event("core.workspace_changed", workspaces=[dict(id="two", path=str(self.other))])
        self.web("save", path=str(self.a), revision=1, content="blocked")
        self.assertFalse(self.payload("save.result")["ok"])
        self.assertEqual(self.a.read_text(), "old")

    def test_tab_from_missing_source_stays_read_only_after_command_focus_and_shrink(self):
        self.event("app.focus_changed", view="plugin:owner", workspace_id="two")
        self.opening(self.a, context=dict(view="plugin:owner", workspace_id=None, session_id=None),
                     presentation="tab")
        self.assertTrue(self.read("ui.set_command_tab")["params"]["focus"])
        self.web("ready")
        self.assertFalse(self.read("ui.set_command_tab")["params"]["focus"])
        state = self.payload()
        self.assertIsNone(state["tabs"][0]["workspace_id"])
        self.assertTrue(state["document"]["read_only"])
        self.event("app.focus_changed", view="command", workspace_id="one")
        self.assertEqual(self.payload("workspace")["root"], str(self.root))
        self.web("slot", slot="right_panel")
        self.assertEqual(self.read("ui.set_right_panel")["params"], dict(open=True, role="inspector"))
        self.assertEqual(self.payload("layout")["slot"], "right_panel")
        self.web("save", path=str(self.a), revision=1, content="blocked")
        self.assertFalse(self.payload("save.result")["ok"])
        self.assertEqual(self.a.read_text(), "old")

    def test_non_command_toggle_and_shrink_use_inspector(self):
        self.event("app.focus_changed", view="plugin:agent-group", workspace_id="two")
        self.event("ui.action", action_id="toggle_preview")
        request = self.read("app.get_state")
        self.send(id=request["id"], ok=True, result={"command_tabs":[{"plugin_id":"file-preview"}]})
        self.assertEqual(self.read("ui.set_right_panel")["params"], dict(open=True, role="inspector"))
        self.web("ready")
        self.assertEqual(self.payload()["root"], str(self.other))
        self.web("slot", slot="command_tab")
        self.read("ui.set_command_tab")
        self.payload("layout")
        self.event("app.focus_changed", view="command", workspace_id="one")
        self.payload("workspace")
        self.web("slot", slot="right_panel")
        self.assertEqual(self.read("ui.set_right_panel")["params"], dict(open=True, role="inspector"))

    def test_ready_tabs_slots_save(self):
        self.opening(self.root,False)
        self.opening(self.root/"missing",False)
        self.opening(self.a)
        self.read("ui.set_right_panel")
        self.event("ui.slot_state",slot="right_panel",visible=True)
        self.web("ready")
        first = self.payload()
        self.assertEqual(first["document"]["source"],"old")
        self.assertEqual(first["anchor"]["end"],4)
        self.web("draft",path=str(self.a),revision=1,content="new")
        self.web("open",path=str(self.b))
        state = self.payload()
        self.assertEqual(len(state["tabs"]),2)
        self.assertTrue(state["tabs"][0]["dirty"])
        self.web("select",path=str(self.a))
        self.assertEqual(self.payload()["draft"],"new")
        self.web("slot",slot="command_tab")
        tab = self.read("ui.set_command_tab")["params"]
        self.assertTrue(tab["focus"])
        self.assertEqual(tab["badge"],"2")
        self.assertEqual(self.payload("layout")["slot"],"command_tab")
        self.event("ui.slot_state",slot="right_panel",visible=False)
        self.event("ui.slot_state",slot="command_tab",visible=True)
        self.web("save",path=str(self.a),content="new",revision=1,savingSeq=9)
        receipt = self.payload("save.result")
        self.assertEqual((receipt["savingSeq"],receipt["baseRevision"],receipt["revision"]),(9,1,2))
        self.read("app.toast")
        self.read("ui.set_command_tab")
        saved = self.payload()
        self.assertEqual(saved["document"]["revision"],2)
        self.assertEqual(self.a.read_text(),"new")
        self.assertIsNone(saved["draft"])
        self.web("save",path=str(self.a),content="stale",revision=1)
        self.assertIn("版本",self.payload("save.result")["error"])
        self.web("slot",slot="right_panel")
        self.read("ui.set_right_panel")
        self.assertEqual(self.payload("layout")["slot"],"right_panel")
        self.event("ui.slot_state",slot="command_tab",visible=False)
        self.event("ui.slot_state",slot="right_panel",visible=True)
        self.web("close",path=str(self.a))
        self.assertEqual(self.payload()["document"]["name"],"b.md")

    def test_updates_and_toggle(self):
        self.event("ui.action",action_id="toggle_preview")
        ask = self.read("app.get_state")
        self.send(id=ask["id"],ok=True,result={"command_tabs":[{"plugin_id":"file-preview"}]})
        self.read("ui.set_command_tab")
        self.opening(self.a)
        self.read("ui.set_command_tab")
        self.web("ready")
        self.read("ui.set_command_tab")
        self.assertFalse(self.payload()["document"]["read_only"])
        self.event("core.workspace_changed",workspaces=[])
        self.read("ui.set_command_tab")
        self.assertTrue(self.payload()["document"]["read_only"])
        self.web("save",path=str(self.a),revision=1,content="oops")
        self.assertFalse(self.payload("save.result")["ok"])
        self.assertEqual(self.a.read_text(),"old")

    def test_grant_revoke_quick_look_fallback(self):
        path = self.root/"a.pdf"
        path.write_bytes(b"%PDF")
        self.opening(path)
        self.read("ui.set_right_panel")
        self.web("ready")
        req = self.read("webview.grant_file_url")
        url = "tether-plugin://file-preview/_file/test"
        self.send(id=req["id"],ok=True,result=dict(url=url,mime_type="application/pdf",size=4))
        self.assertEqual(self.payload()["document"]["file_url"],url)
        self.web("quick_look",path=str(path))
        req = self.read("app.quick_look")
        self.assertEqual(req["params"],dict(path=str(path)))
        self.send(id=req["id"],ok=False,error=dict(code="unavailable",message="unsupported"))
        self.payload("notice")
        self.web("open",path=str(self.a))
        self.assertEqual(self.read("webview.revoke_file_url")["params"]["url"],url)
        self.payload()
        self.web("select",path=str(path))
        req = self.read("webview.grant_file_url")
        self.send(id=req["id"],ok=False,error=dict(code="not_found",message="unknown"))
        self.assertIn("快速查看",self.payload()["document"]["warning"])

    def start_panel(self, path):
        self.opening(path)
        request = self.read("ui.set_right_panel")
        self.send(id=request["id"],ok=True,result={"ok":True})
        self.web("ready")

    def test_external_change_revision_and_conflict(self):
        self.start_panel(self.a)
        self.assertEqual(self.payload()["document"]["revision"],1)
        self.a.write_text("outside")
        self.web("ready")
        self.assertEqual(self.payload()["document"]["revision"],2)
        self.web("save",path=str(self.a),revision=1,content="stale")
        self.assertFalse(self.payload("save.result")["ok"])
        self.web("draft",path=str(self.a),revision=2,content="keep draft")
        self.a.write_text("new baseline")
        self.web("ready")
        state = self.payload()
        self.assertEqual(state["draft"],"keep draft")
        self.assertTrue(state["document"]["conflict"])
        self.assertIn("外部变更",state["document"]["warning"])
        self.assertEqual(state["document"]["revision"],3)
        self.web("ready")
        self.assertEqual(self.payload()["document"]["revision"],3)
        for rev in (2,3):
            self.web("save",path=str(self.a),revision=rev,content="overwrite")
            self.assertFalse(self.payload("save.result")["ok"])
        self.assertEqual(self.a.read_text(),"new baseline")
        self.web("reload",path=str(self.a))
        state = self.payload()
        self.assertIsNone(state["draft"])
        self.assertFalse(state["document"]["conflict"])
        self.assertEqual(state["document"]["source"],"new baseline")

    def test_external_change_before_save_without_refresh(self):
        self.start_panel(self.a)
        self.payload()
        self.a.write_text("external")
        self.web("save",path=str(self.a),revision=1,content="in progress",savingSeq=3)
        self.assertFalse(self.payload("save.result")["ok"])
        state = self.payload()
        self.assertTrue(state["document"]["conflict"])
        self.assertEqual(state["draft"],"in progress")
        self.assertEqual(self.a.read_text(),"external")

    def test_save_then_newer_draft(self):
        self.start_panel(self.a)
        self.payload()
        self.web("save",path=str(self.a),revision=1,content="A",savingSeq=2)
        result = self.payload("save.result")
        self.assertEqual(result["savingSeq"],2)
        self.web("draft",path=str(self.a),revision=result["revision"],content="AB")
        self.read("app.toast")
        self.payload()
        self.web("ready")
        state = self.payload()
        self.assertEqual(state["draft"],"AB")
        self.assertEqual(state["document"]["source"],"A")
        self.assertTrue(state["tabs"][0]["dirty"])

    def test_slot_out_of_order_and_target(self):
        self.opening(self.a)
        old = self.read("ui.set_right_panel")
        self.opening(self.b)
        new = self.read("ui.set_right_panel")
        self.send(id=new["id"],ok=True,result={"ok":True})
        self.send(id=old["id"],ok=False,error={"code":"unavailable"})
        self.web("ready")
        self.assertEqual(self.payload()["document"]["name"],self.b.name)
        self.event("ui.slot_state", slot="right_panel", visible=False)
        self.opening(self.a)
        request = self.read("ui.set_right_panel")
        self.payload()
        self.web("select",path=str(self.b))
        self.payload()
        self.send(id=request["id"],ok=False,error={"code":"unavailable"})
        self.read("app.toast")
        self.assertEqual(self.read("app.reveal_in_finder")["params"]["path"],str(self.a))

    def test_grant_timeout_and_late_revoke(self):
        import select
        pdf = self.root/"x.pdf"
        pdf.write_bytes(b"%PDF")
        self.opening(pdf)
        self.read("ui.set_right_panel")  # 已确认可见，不需要额外 RPC 回执
        self.event("ui.slot_state",slot="right_panel",visible=True)
        self.web("ready")
        request = self.read("webview.grant_file_url")
        self.assertTrue(select.select([self.proc.stdout],[],[],5)[0],"等待授权超时后没有降级状态")
        self.assertIn("快速查看",self.payload()["document"]["warning"])
        url = "tether-plugin://file-preview/_file/late"
        self.send(id=request["id"],ok=True,result=dict(url=url))
        self.assertEqual(self.read("webview.revoke_file_url")["params"]["url"],url)

    def test_html_immediate_and_tree_error(self):
        html = self.root/"a.html"
        html.write_text("<b>hello</b>")
        self.start_panel(html)
        self.assertEqual(self.payload()["document"]["source"],html.read_text())
        self.web("browse",directory="gone",id=37)
        error = self.payload("tree")
        self.assertEqual(error["id"],37)
        self.assertTrue(error["error"])
        self.web("browse",id=38)
        self.assertTrue(self.payload("tree")["items"])

    def test_large_json_draft(self):
        path = self.root/"big.json"
        source = json.dumps(["x"*40]*12150,separators=(",",":"))
        self.assertLess(len(source),512*1024)
        path.write_text(source)
        self.start_panel(path)
        self.payload()
        draft = source.replace("x","b")
        self.web("draft",path=str(path),revision=1,content=draft)
        self.web("ready")
        state = self.payload()
        doc = state["document"]
        self.assertEqual(doc["kind"],"text")
        self.assertFalse(doc["read_only"])
        self.assertEqual(doc["source"],source)
        self.assertEqual(state["draft"],draft)
        self.assertNotIn("pretty",doc)
        self.assertNotIn("data",doc)
        self.assertIn("已关闭结构树预览",doc["warning"])
        self.web("save",path=str(path),revision=1,savingSeq=5,content=draft)
        self.assertTrue(self.payload("save.result")["ok"])
        self.read("app.toast")
        self.payload()
        self.assertEqual(path.read_text(),draft)

    def test_markdown_image_cache(self):
        self.start_panel(self.b)
        self.payload()
        (self.root/"pic.png").write_bytes(b"png")
        for i in (1,2):
            self.web("image",path=str(self.b),src="pic.png",id=i)
        grant = self.read("webview.grant_file_url")
        url = "tether-plugin://file-preview/_file/pic"
        self.send(id=grant["id"],ok=True,result=dict(url=url))
        self.assertEqual([self.payload("image")["id"] for _ in range(2)],[1,2])
        self.web("image",path=str(self.b),src="./pic.png",id=3)
        self.assertEqual(self.payload("image")["url"],url)
        self.web("open",path=str(self.a))
        self.assertEqual(self.read("webview.revoke_file_url")["params"]["url"],url)
        self.payload()

    def test_live_draft_parse(self):
        self.web("ready")
        self.payload()
        for ext,original,draft,field,expect in (
            ("json","{}",'{"new":1}',"data",{"new":1}),
            ("csv","old","a,b\n1,2","rows",[["1","2"]]),
            ("json","{}",'{"new":',"kind","text"),
        ):
            path = self.root/("a."+ext)
            path.write_text(original)
            self.web("open",path=str(path))
            self.payload()
            self.web("draft.preview",path=str(path),id=12,content=draft)
            parsed = self.payload("draft.preview")["document"]
            self.assertEqual(parsed[field],expect)
            if expect=="text":
                self.assertIn("column",parsed["warning"])
            self.assertEqual(path.read_text(),original)

    def test_conflict_new_input_survives_tab_switch(self):
        self.start_panel(self.a)
        self.payload()
        self.a.write_text("external")
        self.web("save",path=str(self.a),revision=1,savingSeq=4,content="A")
        receipt = self.payload("save.result")
        self.assertFalse(receipt["ok"])
        self.assertTrue(receipt["conflict"])
        state = self.payload()
        self.assertEqual(receipt["revision"],2)
        self.assertEqual(state["document"]["revision"],receipt["revision"])
        self.web("draft",path=str(self.a),revision=2,editSeq=5,content="AB")
        self.web("open",path=str(self.b))
        self.payload()
        self.web("select",path=str(self.a))
        restored = self.payload()
        self.assertTrue(restored["document"]["conflict"])
        self.assertEqual(restored["draft"],"AB")
        self.assertEqual(restored["syncedSeq"],5)
        self.web("save",path=str(self.a),revision=2,savingSeq=5,content="AB")
        self.assertFalse(self.payload("save.result")["ok"])
        self.assertEqual(self.a.read_text(),"external")

    def test_undo_rejects_delayed_draft(self):
        self.start_panel(self.a)
        self.payload()
        self.web("draft",path=str(self.a),revision=1,editSeq=1,content="draft")
        self.web("draft",path=str(self.a),revision=1,editSeq=2,content=None)
        self.web("draft",path=str(self.a),revision=1,editSeq=1,content="draft")
        self.web("ready")
        state = self.payload()
        self.assertIsNone(state["draft"])
        self.assertEqual(state["syncedSeq"],2)
        self.web("save",path=str(self.a),revision=1,savingSeq=2,content="old")
        self.assertTrue(self.payload("save.result")["ok"])
        self.read("app.toast")
        self.assertEqual(self.payload()["document"]["source"],"old")
        self.assertEqual(self.a.read_text(),"old")

    def test_synced_undo_then_external_refresh(self):
        self.start_panel(self.a)
        initial = self.payload()
        self.web("draft",path=str(self.a),revision=1,editSeq=1,content="temporary")
        self.web("draft",path=str(self.a),revision=1,editSeq=2,content=None)
        self.a.write_text("external")
        self.web("ready")
        refreshed = self.payload()
        self.assertEqual(refreshed["document"]["revision"],2)
        self.assertFalse(refreshed["document"]["conflict"])
        self.assertIsNone(refreshed["draft"])
        self.assertEqual(refreshed["syncedSeq"],2)
        subprocess.run(["node","tests/web_regression.js","--undo-refresh"],cwd=BASE,
                       input=json.dumps(dict(initial=initial,refreshed=refreshed)),
                       text=True,check=True,timeout=10)
        self.assertEqual(self.a.read_text(),"external")

    def test_hidden_then_reopen_timeout(self):
        import select
        self.start_panel(self.a)
        self.payload()
        self.event("ui.slot_state",slot="right_panel",visible=True)
        self.event("ui.slot_state",slot="right_panel",visible=False)
        self.opening(self.b)
        self.read("ui.set_right_panel")
        self.payload()
        self.assertTrue(select.select([self.proc.stdout],[],[],5)[0],"历史 ready 不应阻止超时回退")
        self.assertEqual(self.read("app.toast")["params"]["tone"],"warning")
        self.assertEqual(self.read("app.reveal_in_finder")["params"]["path"],str(self.b))

    def test_invalid_notebook_draft_always_replies(self):
        path = self.root/"broken.ipynb"
        path.write_text('{"cells":[]}')
        self.start_panel(path)
        self.payload()
        for i,cells in enumerate([None,[1],[dict(cell_type="code",source=None)],
                                  [dict(cell_type="code",source=[],outputs={})],
                                  [dict(cell_type="code",source="",outputs=[None])],
                                  [dict(cell_type="code",source="",outputs=[{"data":None}])]]):
            self.web("draft.preview",path=str(path),id=i,content=json.dumps({"cells":cells}))
            response = self.payload("draft.preview")
            self.assertEqual(response["id"],i)
            self.assertEqual(response["document"]["kind"],"text")
            self.assertIn("Notebook",response["document"]["warning"])

    def test_markdown_missing_then_grant_retry(self):
        self.start_panel(self.b)
        self.payload()
        self.web("image",path=str(self.b),src="missing.png",id=41)
        self.assertEqual(self.payload("image"),dict(type="image",id=41,url=None))
        (self.root/"missing.png").write_bytes(b"png")
        self.web("image",path=str(self.b),src="missing.png",id=42)
        grant = self.read("webview.grant_file_url")
        self.send(id=grant["id"],ok=False,error=dict(code="unavailable"))
        self.assertEqual(self.payload("image"),dict(type="image",id=42,url=None))
        self.web("image",path=str(self.b),src="missing.png",id=43)
        grant = self.read("webview.grant_file_url")
        url = "tether-plugin://file-preview/_file/found"
        self.send(id=grant["id"],ok=True,result={"url":url})
        self.assertEqual(self.payload("image"),dict(type="image",id=43,url=url))

    def test_failed_slot_move_restores_layout_and_keeps_file_grant(self):
        photo = self.root/"preview.jpg"
        photo.write_bytes(b"jpeg")
        self.start_panel(photo)
        grant = self.read("webview.grant_file_url")
        url = "tether-plugin://file-preview/_file/image"
        self.send(id=grant["id"],ok=True,result=dict(url=url,mime_type="image/jpeg"))
        self.assertEqual(self.payload()["document"]["file_url"],url)
        self.web("slot",slot="command_tab")
        request = self.read("ui.set_command_tab")
        self.assertEqual(self.payload("layout")["slot"],"command_tab")
        self.send(id=request["id"],ok=False,error=dict(code="unavailable",message="无法挂载"))
        self.assertEqual(self.payload("layout")["slot"],"right_panel")
        self.assertIn("恢复原布局",self.payload("notice")["text"])
        # 失败不触发 Finder 或 revoke，只有真正关闭时才回收原句柄。
        self.event("ui.slot_state",slot="right_panel",visible=False)
        self.assertEqual(self.read("webview.revoke_file_url")["params"]["url"],url)

    def test_host_move_retains_url_until_last_slot_really_closes(self):
        import select
        pdf = self.root/"pages.pdf"
        pdf.write_bytes(b"%PDF")
        self.start_panel(pdf)
        grant = self.read("webview.grant_file_url")
        url = "tether-plugin://file-preview/_file/pages"
        self.send(id=grant["id"],ok=True,result=dict(url=url,mime_type="application/pdf"))
        self.assertEqual(self.payload()["document"]["file_url"],url)
        self.event("ui.slot_state",slot="right_panel",visible=True)
        self.event("ui.slot_state",slot="right_panel",visible=False)
        self.event("ui.slot_state",slot="command_tab",visible=True)
        self.assertEqual(self.payload("layout")["slot"],"command_tab")
        self.assertFalse(select.select([self.proc.stdout],[],[],0.3)[0])
        self.event("ui.slot_state",slot="command_tab",visible=False)
        self.assertFalse(select.select([self.proc.stdout],[],[],0.05)[0])
        self.assertTrue(select.select([self.proc.stdout],[],[],1)[0])
        self.assertEqual(self.read("webview.revoke_file_url")["params"]["url"],url)

    def test_background_tab_open_png_keeps_one_grant_before_and_after_visibility(self):
        self.start_panel(self.a)
        self.payload()
        self.web("slot",slot="command_tab")
        self.read("ui.set_command_tab")
        self.payload("layout")
        self.event("ui.slot_state",slot="command_tab",visible=True)
        self.event("ui.slot_state",slot="command_tab",visible=False)
        for visible_first in (True,False):
            path = self.root/f"{visible_first}.png"
            path.write_bytes(b"\x89PNG\r\n\x1a\n")
            self.opening(path)
            self.read("ui.set_right_panel")
            grant = self.read("webview.grant_file_url")
            url = "tether-plugin://file-preview/_file/"+path.stem
            if visible_first:
                self.event("ui.slot_state",slot="right_panel",visible=True)
                self.web("ready")
            self.send(id=grant["id"],ok=True,result=dict(url=url,mime_type="image/png"))
            self.assertEqual(self.payload()["document"]["file_url"],url)
            if not visible_first:
                self.event("ui.slot_state",slot="right_panel",visible=True)
                self.web("ready")
                self.assertEqual(self.payload()["document"]["file_url"],url)
            self.web("quick_look",path=str(path))
            self.assertEqual(self.read("app.quick_look")["params"]["path"],str(path))
            self.event("ui.slot_state",slot="right_panel",visible=False)
            self.assertEqual(self.read("webview.revoke_file_url")["params"]["url"],url)

    def test_same_tab_remount_replays_grant_or_waits_for_reply(self):
        import time
        png = self.root/"photo.png"
        png.write_bytes(b"\x89PNG\r\n\x1a\n")
        self.event("settings.updated",settings={"default_open_slot":"command_tab"})
        self.opening(png)
        self.read("ui.set_command_tab")
        self.event("ui.slot_state",slot="command_tab",visible=True)
        self.web("ready")
        self.read("ui.set_command_tab")
        grant = self.read("webview.grant_file_url")
        url = "tether-plugin://file-preview/_file/initial"
        self.send(id=grant["id"],ok=True,result=dict(url=url,mime_type="image/png"))
        self.assertEqual(self.payload()["document"]["file_url"],url)
        for ready_first in (True,False):
            self.event("ui.slot_state",slot="command_tab",visible=False)
            time.sleep(0.1)
            self.event("ui.slot_state",slot="command_tab",visible=True)
            self.assertEqual(self.read("webview.revoke_file_url")["params"]["url"],url)
            self.read("ui.set_command_tab")
            grant = self.read("webview.grant_file_url")
            url = "tether-plugin://file-preview/_file/reopened-"+str(ready_first)
            if ready_first:
                self.web("ready")
            self.send(id=grant["id"],ok=True,result=dict(url=url,mime_type="image/png"))
            self.assertEqual(self.payload()["document"]["file_url"],url)
            if not ready_first:
                self.web("ready")
                self.assertEqual(self.payload()["document"]["file_url"],url)
            # 以确定的下一帧检查没有多余的 revoke、grant 或报错。
            self.web("quick_look",path=str(png))
            self.assertEqual(self.read("app.quick_look")["params"]["path"],str(png))

    def test_png_rebuild_replaces_grant_after_initial_ready_and_remount(self):
        import time
        png = self.root/"preview.png"
        png.write_bytes(b"\x89PNG\r\n\x1a\n")
        self.start_panel(png)
        url = "tether-plugin://file-preview/_file/initial"
        grant = self.read("webview.grant_file_url")
        self.send(id=grant["id"],ok=True,result=dict(url=url,mime_type="image/png"))
        self.assertEqual(self.payload()["document"]["file_url"],url)

        for stage in ("initial", "remounted"):
            if stage == "remounted":
                self.event("ui.slot_state",slot="right_panel",visible=False)
                time.sleep(0.1)
                self.event("ui.slot_state",slot="right_panel",visible=True)
                self.assertEqual(self.read("webview.revoke_file_url")["params"]["url"],url)
                grant = self.read("webview.grant_file_url")
                url = "tether-plugin://file-preview/_file/remounted"
                self.send(id=grant["id"],ok=True,result=dict(url=url,mime_type="image/png"))
                self.assertEqual(self.payload()["document"]["file_url"],url)
                self.web("ready")
                self.assertEqual(self.payload()["document"]["file_url"],url)

            # 没有切槽的新 ready 是页面重建，不能继续复用已经交付的授权。
            self.web("ready")
            self.assertEqual(self.read("webview.revoke_file_url")["params"]["url"],url)
            grant = self.read("webview.grant_file_url")
            self.assertEqual(grant["params"]["path"],str(png))
            url = "tether-plugin://file-preview/_file/rebuilt-"+stage
            self.send(id=grant["id"],ok=True,result=dict(url=url,mime_type="image/png"))
            self.assertEqual(self.payload()["document"]["file_url"],url)
