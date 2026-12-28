from __future__ import annotations

import base64
import io
import json
from pathlib import Path
from unittest.mock import patch
import sqlite3
import sys
import tarfile
import tempfile
import unittest
import zipfile

BASE = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(BASE))
from containers import archive, database, MAX_BYTES, MAX_ENTRIES
from fs_tree import browse, parse_anchor, save, digest, TEXT_LIMIT
from previewers import preview
from main import Plugin


class PreviewTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(dir=BASE)
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name) / "project"
        self.root.mkdir()

    def test_toggle_before_first_focus_does_not_assume_workspace(self):
        frames = []
        with patch("main.emit", frames.append):
            plugin = Plugin()
            plugin.handle(dict(event="host.init", params=dict(
                snapshot={"workspaces": [dict(id="command", path=str(self.root))]},
                app={"active_workspace_id": "command"})))
            request = frames.pop()
            self.assertEqual(request["method"], "app.get_focus_context")
            plugin.handle(dict(event="ui.action", params={"action_id": "toggle_preview"}))
            self.assertEqual(frames.pop()["method"], "ui.render")
            self.assertIsNone(plugin.tree_root)
            plugin.handle(dict(event="app.focus_changed", params=dict(view="plugin:owner", workspace_id=None)))
            plugin.handle(dict(id=request["id"], ok=True, result=dict(view="command", workspace_id="command")))
            self.assertIsNone(plugin.tree_root)

    def test_first_focus_binds_only_legacy_source_to_workspace(self):
        path = self.put("entry.py", "text")
        for explicit in (False, True):
            with self.subTest(explicit=explicit), patch("main.emit") as emit:
                plugin = Plugin()
                plugin.roots["project"] = self.root
                params = dict(path=str(path))
                if explicit:
                    params["context"] = dict(view="command", workspace_id=None, session_id=None)
                plugin.handle(dict(id="open", method="ui.open_file", params=params))
                plugin.message(dict(type="ready"))
                plugin.apply_focus(dict(view="command", workspace_id="project", session_id="a"))
                state = emit.call_args.args[0]["params"]["payload"]
                self.assertEqual(state["scope"], "command:a")
                self.assertEqual(state["root"], None if explicit else str(self.root))
                self.assertEqual(state["document"]["read_only"], explicit)

    def put(self, name, data):
        path = self.root / name
        path.write_bytes(data if isinstance(data, bytes) else data.encode())
        return path

    def pack(self, name, files):
        path = self.root / name
        with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
            for key, text in files.items():
                z.writestr(key, text)
        return path

    def test_lazy_tree(self):
        for name in ("src", "dist", ".git", "node_modules", "target", ".next", ".venv", "__pycache__", ".tether-local"):
            (self.root / name).mkdir()
            self.put(name+"/appMain.py", "")
        for name in (".env", "file10", "file2"):
            self.put(name, "")
        def names(**kw):
            return [x["name"] for x in browse(self.root, **kw)["items"]]
        self.assertEqual(names(), ["src","file2","file10"])
        self.assertEqual(names(hidden=True), ["src",".env","file2","file10"])
        self.assertEqual(names(directory="src"), ["appMain.py"])
        self.assertEqual(names(query="aMp", hidden=True), ["appMain.py"])
        with self.assertRaises(ValueError):
            browse(self.root, "..")

    def test_anchors(self):
        for key, expected in [("L42",(42,1,42)), ("L42C10",(42,10,42)),
                              ("#L10-L20",(10,1,20)), ("42:8",(42,8,42)),
                              ("#L12C3-L20",(12,3,20))]:
            self.assertEqual(tuple(parse_anchor(key).values()),expected)
        self.assertIsNone(parse_anchor("foo"))

    def test_anchor_is_sent_once_per_open_even_after_multiple_saves(self):
        path = self.put("link.py", "first\nsecond\nthird")
        plugin = Plugin()
        plugin.roots["project"] = self.root
        frames = []
        opening = dict(id="open", method="ui.open_file", params=dict(
            path=str(path), anchor="#L2C3-L3", context=dict(workspace_id="project")))
        with patch("main.emit", frames.append):
            plugin.handle(opening)
            plugin.message(dict(type="ready"))
            for revision in (1, 2):
                plugin.message(dict(type="save", scope="command_draft:project", path=str(path),
                                    revision=revision, savingSeq=revision,
                                    content=f"first\nsecond\nthird {revision}"))
            plugin.handle(opening)
        states = [f["params"]["payload"] for f in frames
                  if f.get("method") == "webview.post_message" and f["params"]["payload"]["type"] == "state"]
        anchor = dict(line=2, column=3, end=3)
        self.assertEqual([state["anchor"] for state in states], [anchor, None, None, anchor])
        self.assertEqual(path.read_text(), "first\nsecond\nthird 2")

    def test_atomic_write_boundaries_conflicts(self):
        outside = self.put("../outside", "safe").resolve()
        link = self.root/"link"
        link.symlink_to(outside)
        folder = self.root/"dir"
        folder.symlink_to(outside.parent)
        for path in (outside, link, folder/"outside"):
            self.assertTrue(preview(path,self.root)["read_only"])
            with self.assertRaises(ValueError):
                save(self.root,path,"bad",digest(b"safe"))
        self.assertEqual(outside.read_text(),"safe")
        path = self.put("hello", "old")
        path.chmod(0o751)
        inode = path.stat().st_ino
        save(self.root,path,"新",digest(b"old"))
        self.assertNotEqual(inode,path.stat().st_ino)
        self.assertEqual(path.stat().st_mode & 0o777,0o751)
        with self.assertRaises(ValueError):
            save(self.root,path,"oops",digest(b"old"))
        self.assertEqual(path.read_text(),"新")

    def test_source_truncation_and_binary(self):
        doc = preview(self.put("demo.py","print(1)\n"),self.root)
        self.assertEqual((doc["language"],doc["lines"],doc["read_only"]),("python",2,False))
        self.assertEqual(preview(self.put("README","hi"))["kind"],"text")
        long = preview(self.put("huge.log", b"x"*(TEXT_LIMIT-1)+"中".encode()),self.root)
        self.assertTrue(long["truncated"] and long["read_only"])
        self.assertEqual(len(long["source"]),TEXT_LIMIT-1)
        binary = preview(self.put("unknown",b"A\0\xff"*3000))
        self.assertIn("41 00 ff",binary["dump"])
        self.assertEqual(len(binary["dump"].splitlines()),256)

    def test_markdown_html_svg_and_urls(self):
        for name,kind in [("x.mdx","markdown"),("x.md","markdown"),("x.htm","html"),("x.svg","image")]:
            doc = preview(self.put(name,"<script>1</script>"))
            self.assertEqual(doc["kind"],kind)
            self.assertEqual(doc["source"],"<script>1</script>")
            if kind=="markdown":
                self.assertEqual(doc["base_dir"],str(self.root))
        png = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=")
        doc = preview(self.put("x.png",png))
        self.assertEqual((doc["width"],doc["height"]),(1,1))
        for ext, kind in [("mp4","media"),("ogg","media"),("pdf","pdf"),("woff2","font")]:
            doc = preview(self.put("x."+ext,b"\0"))
            self.assertEqual(doc["kind"],kind)
            self.assertIn("file_url",doc)

    def test_csv_tsv(self):
        doc = preview(self.put("x.csv",'a,b\n'+ '1,"x,y"\n'*510))
        self.assertEqual(doc["count"],510)
        self.assertEqual(len(doc["rows"]),500)
        self.assertEqual(doc["rows"][0],["1","x,y"])
        self.assertEqual(preview(self.put("x.tsv","a\tb\n1\t2"))["headers"],["a","b"])

    def test_json(self):
        doc = preview(self.put("x.json",'{"a":[1]}'))
        self.assertIn("\n",doc["pretty"])
        self.assertEqual(doc["data"]["a"],[1])
        self.assertEqual(preview(self.put("x.jsonl","1\ntrue"))["data"],[1,True])
        bad = preview(self.put("bad.json","{"))
        self.assertEqual(bad["kind"],"text")
        self.assertIn("column",bad["warning"])

    def test_notebook(self):
        data = {"cells":[{"cell_type":"markdown","source":["# A"]},
                         {"cell_type":"code","source":"1","outputs":[
                             {"data":{"text/plain":["1"],"image/png":"YQ=="}},
                             {"output_type":"error","traceback":["bad"]}]}]}
        cells = preview(self.put("x.ipynb",json.dumps(data)))["cells"]
        self.assertEqual(cells[0]["source"],"# A")
        self.assertEqual(cells[1]["outputs"],[dict(text="1",image="data:image/png;base64,YQ=="),
                                               dict(text="bad",image=None)])

    def test_sqlite_read_only(self):
        path = self.root/"test #?.db"
        db = sqlite3.connect(str(path))
        db.execute('create table "a""b"(n int)')
        db.executemany('insert into "a""b" values (?)',[(i,) for i in range(101)])
        db.commit()
        db.close()
        before = path.read_bytes(),path.stat().st_mtime_ns
        doc = preview(path)
        self.assertEqual(doc["tables"][0]["count"],101)
        self.assertIn("CREATE TABLE",doc["tables"][0]["schema"])
        self.assertEqual(database(path,'a"b',1)["rows"],[["100"]])
        with self.assertRaises(ValueError):
            database(path,"missing")
        self.assertEqual(before,(path.read_bytes(),path.stat().st_mtime_ns))
        self.assertEqual(list(self.root.iterdir()),[path])

    def test_zip_limits(self):
        zip_path = self.pack("x.zip",{"../bad":"a","/abs":"bad","ok.txt":"hello","folder/":""})
        self.assertEqual([i["path"] for i in preview(zip_path)["entries"]],["ok.txt","folder/"])
        self.assertEqual(archive(zip_path,"ok.txt")["source"],"hello")
        with self.assertRaises(ValueError):
            archive(zip_path,"../bad")
        for files in ({"bomb":b"x"*(MAX_BYTES+1)}, {str(i):"" for i in range(MAX_ENTRIES+1)}):
            with self.assertRaises(ValueError):
                archive(self.pack("bomb.zip",files))

    def test_tar_limits(self):
        for ext, mode in [("tar","w"),("tgz","w:gz"),("tar.bz2","w:bz2"),("tar.xz","w:xz")]:
            path = self.root/("x."+ext)
            with tarfile.open(path,mode) as z:
                for name in ("../bad","ok"):
                    item = tarfile.TarInfo(name)
                    item.size = 2
                    z.addfile(item,io.BytesIO(b"hi"))
            self.assertEqual(len(preview(path)["entries"]),1)
            self.assertEqual(archive(path,"ok")["source"],"hi")
        path = self.root/"bomb.tar.gz"
        with tarfile.open(path,"w:gz") as z:
            item = tarfile.TarInfo("bomb")
            item.size = MAX_BYTES
            z.addfile(item,io.BytesIO(b"x"*MAX_BYTES))
        with self.assertRaises(ValueError):
            archive(path)

    def test_office(self):
        doc = self.pack("x.docx",{"word/document.xml":"""<document xmlns="w"><body>
          <p><pPr><pStyle val="Heading1"/></pPr><r><t>标题</t></r></p>
          <tbl><tr><tc><p><t>内容</t></p></tc></tr></tbl></body></document>"""})
        self.assertEqual(preview(doc)["blocks"],[dict(text="标题",heading=True),dict(rows=[["内容"]])])
        sheet = """<worksheet xmlns="s"><sheetData><row><c t="s"><v>0</v></c></row>
          <row><c r="B2"><v>42</v></c></row></sheetData></worksheet>"""
        book = self.pack("x.xlsx",{"xl/sharedStrings.xml":'<sst xmlns="s"><si><t>名称</t></si></sst>',
                                    "xl/worksheets/sheet1.xml":sheet,"xl/worksheets/sheet2.xml":sheet})
        sheets = preview(book)["sheets"]
        self.assertEqual(sheets[1]["headers"],["名称"])
        self.assertEqual(sheets[0]["rows"],[["","42"]])
        ppt = self.pack("x.pptx",{"ppt/slides/slide2.xml":'<s xmlns="p"><p><t>幻灯片</t></p></s>'})
        self.assertEqual(preview(ppt)["slides"],[["幻灯片"]])

    def test_sqlite_wal_and_snapshot_warning(self):
        from unittest.mock import patch
        path = self.root/"recent ?#.db"
        writer = sqlite3.connect(str(path))
        self.addCleanup(writer.close)
        self.assertEqual(writer.execute("PRAGMA journal_mode=WAL").fetchone()[0],"wal")
        writer.execute("PRAGMA wal_autocheckpoint=0")
        writer.execute("CREATE TABLE logs(value)")
        writer.execute("PRAGMA wal_checkpoint(TRUNCATE)")
        writer.execute("INSERT INTO logs VALUES ('committed')")
        writer.commit()
        self.assertGreater(Path(str(path)+"-wal").stat().st_size,0)
        tempdir_patch = patch("tempfile.tempdir", str(self.root.parent))
        tempdir_patch.start()
        self.addCleanup(tempdir_patch.stop)

        def inventory():
            return {f.name:(f.read_bytes(),f.stat().st_mtime_ns) for f in self.root.iterdir()}

        shm = Path(str(path)+"-shm")
        self.assertTrue(shm.is_file())
        before = inventory()
        self.assertEqual(database(path)["rows"],[["committed"]])
        self.assertEqual(inventory(),before)
        with patch("containers.SNAPSHOT_LIMIT", 1):
            result = database(path)
            self.assertTrue(result["snapshot"])
            self.assertIn("数据库较大，当前快照可能不包含最新未合并的 WAL 提交",result["warning"])
            self.assertEqual(result["rows"],[])
        self.assertEqual(inventory(),before)
        self.assertEqual(list(self.root.parent.iterdir()),[self.root])

    def test_wal_without_shm_leaves_original_directory_untouched(self):
        from unittest.mock import patch
        source = self.root.parent/"live.db"
        writer = sqlite3.connect(str(source))
        self.addCleanup(writer.close)
        writer.execute("PRAGMA journal_mode=WAL")
        writer.execute("PRAGMA wal_autocheckpoint=0")
        writer.execute("CREATE TABLE logs(value)")
        writer.execute("PRAGMA wal_checkpoint(TRUNCATE)")
        writer.execute("INSERT INTO logs VALUES ('wal only')")
        writer.commit()
        path = self.root/"offline.db"
        path.write_bytes(source.read_bytes())
        wal = Path(str(path)+"-wal")
        wal.write_bytes(Path(str(source)+"-wal").read_bytes())
        self.assertGreater(wal.stat().st_size,0)
        before = {p:(p.read_bytes(),p.stat().st_mtime_ns) for p in self.root.iterdir()}
        with patch("tempfile.tempdir",str(self.root.parent)):
            self.assertEqual(database(path)["rows"],[["wal only"]])
        self.assertEqual(before,{p:(p.read_bytes(),p.stat().st_mtime_ns) for p in self.root.iterdir()})
        self.assertFalse(Path(str(path)+"-shm").exists())
        wal.write_bytes(b"")
        self.assertEqual(database(path)["rows"],[])
        self.assertFalse(Path(str(path)+"-shm").exists())

    def test_manifest_settings(self):
        import re
        # 系统 Python 3.9 尚无 tomllib，只读取本清单的单行标量和内联选项。
        manifest = (BASE/"plugin.toml").read_text()
        schema = json.loads((BASE.parents[1]/"schemas/plugin-manifest-v3.schema.json").read_text())
        fields = schema["$defs"]["SettingField"]
        settings = {}
        for section in manifest.split("[[settings]]")[1:]:
            item = {}
            for name,raw in re.findall(r'^(\w+)\s*=\s*(\[.*?\]|[^\n]+)',section,re.M|re.S):
                if name=="options":
                    raw = re.sub(r'(value|label)\s*=',r'"\1":',raw)
                    raw = re.sub(r',\s*\]',']',raw)
                item[name] = json.loads(raw)
            self.assertFalse(set(item)-fields["properties"].keys())
            self.assertTrue(set(fields["required"])<=set(item))
            self.assertRegex(item["key"],fields["properties"]["key"]["pattern"])
            self.assertIn(item["kind"],fields["properties"]["kind"]["enum"])
            self.assertTrue(item["label"].strip())
            self.assertNotIn(item["key"],settings)
            settings[item["key"]]=item
        for key,value in (("allow_edit",True),("show_hidden",False)):
            self.assertEqual(settings[key]["kind"],"boolean")
            self.assertIs(settings[key]["default"],value)
        slots = settings["default_open_slot"]
        self.assertEqual(slots["kind"],"select")
        self.assertIn(slots["default"],[s["value"] for s in slots["options"]])

    def test_manifest_card_surface_and_webview_boundary(self):
        manifest = (BASE / "plugin.toml").read_text()
        top, rest = manifest.split("[webview]", 1)
        self.assertIn('slots = ["popover", "right_panel", "command_tab"]', top)
        webview_section = rest.split("[[", 1)[0]
        self.assertIn('slots = ["right_panel", "command_tab"]', webview_section)
        self.assertNotIn('"popover"', webview_section)
        self.assertIn('scope = "context"', top)
        self.assertIn('requires = ["workspace"]', top)
        self.assertIn('surfaces = ["card", "panel", "tab"]', top)
        self.assertIn("panel_header = false", top)
        self.assertIn("popover_header = false", top)
        self.assertIn('mode = "popover"', top)

    def test_popover_card_empty_and_with_recent_files(self):
        plugin = Plugin()
        plugin.roots["ws"] = self.root
        plugin.bucket.tree_workspace_id = "ws"
        empty_card = plugin.build_popover_card()
        self.assertEqual(empty_card["kind"], "column")
        head, hero = empty_card["children"]
        self.assertEqual(head["children"][-1]["action_id"], "card_close")
        self.assertEqual(hero["node_style"]["elevation"], "card")
        self.assertTrue(hero["node_style"]["inner_highlight"])
        self.assertIn("暂无可预览文件", json.dumps(hero, ensure_ascii=False))
        self.assertEqual(head["children"][0]["node_style"]["width"], 30)
        paths = [self.put(f"f{i}.py", "x" * (i + 10)) for i in range(5)]
        for p in paths:
            plugin.bucket.select(p, "ws")
        plugin.bucket.tabs[paths[3]]["draft"] = "dirty"
        card = plugin.build_popover_card()
        head, hero, recent_col = card["children"]
        for section in (hero, recent_col):
            self.assertEqual(section["node_style"]["radius"], 14)
            self.assertTrue(section["node_style"]["inner_highlight"])
        self.assertIn("f4.py", json.dumps(hero))
        self.assertEqual([b["label"] for b in hero["children"][1]["children"]], ["PY", "14 B", "1 行"])
        self.assertEqual([b.get("icon") for b in head["children"][-4:]], ["arrow-left", None, "arrow-right", "close"])
        self.assertEqual(recent_col["key"], "fp-card-recent")
        recent_rows = recent_col["children"][1:]
        self.assertEqual(len(recent_rows), 3)
        self.assertEqual(recent_rows[0]["action_id"], "card_select_file")
        self.assertTrue(recent_rows[0]["popover_trigger"])
        self.assertEqual(recent_rows[0]["payload"]["path"], str(paths[3]))
        self.assertIn("● PY", json.dumps(recent_rows[0], ensure_ascii=False))
        with patch("main.emit") as emit:
            plugin.handle(dict(event="ui.action", params=dict(action_id="card_next")))
            last = emit.call_args.args[0]["params"]["root"]
        self.assertEqual(last["children"][2]["children"][1]["payload"]["path"], str(paths[0]))
        self.assertEqual(len(last["children"][2]["children"]), 2)

    def test_card_bounded_read_dirty_and_missing(self):
        plugin = Plugin()
        self.assertIn("card_close", json.dumps(plugin.build_popover_card()))
        path = self.put("big.pdf", "%PDF")
        plugin.roots["ws"] = self.root
        plugin.bucket.select(path, "ws")
        with patch("main.preview", side_effect=AssertionError), patch.object(Path, "open") as opened:
            opened.return_value.__enter__.return_value.read.return_value = b"%PDF"
            plugin.build_popover_card()
            opened.return_value.__enter__.return_value.read.assert_called_once_with(4097)
            opened.reset_mock()
            plugin.bucket.tabs[path]["draft"] = "first line\nsecond line\nthird line"
            card = json.dumps(plugin.build_popover_card())
            opened.assert_not_called()
            self.assertIn("first line", card)
            self.assertIn("second line", card)
            self.assertNotIn("third line", card)
        del plugin.bucket.tabs[path]["draft"]
        path.unlink()
        self.assertIn("card_close", json.dumps(plugin.build_popover_card()))

    def test_candidate_rechecks_path_before_preview(self):
        plugin = Plugin()
        plugin.roots["ws"] = self.root
        plugin.bucket.tree_workspace_id = "ws"
        plugin.popover_visible = True
        outside = self.root.parent / "private.txt"
        outside.write_text("secret")
        target = self.put("link.txt", "original")
        frames = []
        with patch("main.emit", frames.append):
            plugin.render_popover()
            payload = frames[-1]["params"]["root"]["children"][1]["children"][1]["payload"]
            target.unlink()
            for expected in ("文件已移除", "文件路径已变化"):
                plugin.handle(dict(event="ui.action", params=dict(action_id="card_select_file", payload=payload)))
                self.assertIsNone(plugin.bucket.current)
                self.assertIn(expected, json.dumps(frames[-1], ensure_ascii=False))
                if not target.is_symlink():
                    target.symlink_to(outside)
            target.unlink()
            target.write_bytes(b"abc\0def")
            plugin.handle(dict(event="ui.action", params=dict(action_id="card_select_file", payload=payload)))
            self.assertIn("非文本文件", json.dumps(frames[-1], ensure_ascii=False))
            target.write_bytes(b"x" * (TEXT_LIMIT + 1))
            self.assertIn("512 KiB", json.dumps(plugin.build_popover_card(), ensure_ascii=False))

    def test_web_interactions(self):
        import subprocess
        subprocess.run(["node","tests/web_regression.js"],cwd=BASE,check=True,timeout=10)
