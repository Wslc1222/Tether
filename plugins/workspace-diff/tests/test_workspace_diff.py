from __future__ import annotations

import json
import stat
import subprocess
import sys
import tempfile
import unittest
from hashlib import sha256
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from git_backend import (
    Change,
    MAX_PEEK_LINE_CHARS,
    MAX_PEEK_LINES,
    MAX_PREVIEW_BYTES,
    Repository,
    discover_repositories,
    new_lines,
    save,
)
from main import WorkspaceDiff
from ui import CARD_HEIGHT, LIST_CHROME, MODAL, PANEL, PEEK_BASE_HEIGHT, PEEK_LINE_HEIGHT, PEEK_NOTE_HEIGHT, POPOVER, TAB, _node_vertical_space


def walk(node):
    yield node
    for child in node.get("children", []):
        yield from walk(child)


class WorkspaceDiffTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name).resolve()
        self.root = self.base / "repo"
        self.root.mkdir()
        self.git("init", "-q")
        self.git("config", "user.email", "test@example.com")
        self.git("config", "user.name", "Test")
        self.git("config", "commit.gpgsign", "false")

    def git(self, *args):
        subprocess.run(["git", *args], cwd=self.root, check=True, stdout=subprocess.PIPE)

    def commit(self):
        self.git("add", ".")
        self.git("commit", "-qm", "initial")

    def test_no_repo_and_unborn_head(self):
        self.assertIsNone(Repository.discover(self.base))
        repo = Repository.discover(self.root)
        self.assertFalse(repo.has_head)
        self.assertEqual(repo.changes(), [])
        (self.root / "added").write_text("one\ntwo")
        self.git("add", "added")
        (self.root / "new").write_text("未跟踪\n")
        added, new = repo.changes()
        self.assertEqual(added, Change("added", "A", 2, 0))
        self.assertEqual(new, Change("new", "?", 1, 0))
        self.assertEqual(repo.preview(added).original, "")
        self.assertEqual(repo.preview(new).modified, "未跟踪\n")

    def test_status_and_counts_relative_to_head(self):
        (self.root / "modified").write_text("start\nold\n")
        (self.root / "deleted").write_text("gone\n")
        (self.root / "old name").write_text("one\ntwo\nthree\n")
        self.commit()
        (self.root / "modified").write_text("start\nnew\n")
        (self.root / "deleted").unlink()
        (self.root / "added").write_text("one\n")
        self.git("add", ".")
        (self.root / "modified").write_text("start\nnew\nextra\n")
        self.git("mv", "old name", "新 名")
        (self.root / "新 名").write_text("one\ntwo\nthree\nfour\n")
        (self.root / "tab\tfile").write_text("a\nb")
        repo = Repository.discover(self.root)
        self.assertTrue(repo.has_head)
        self.assertEqual(repo.changes(), [
            Change("added", "A", 1, 0), Change("deleted", "D", 0, 1),
            Change("modified", "M", 2, 1), Change("tab\tfile", "?", 2, 0),
            Change("新 名", "R", 1, 0, "old name"),
        ])
        added, deleted, modified, _, renamed = map(repo.preview, repo.changes())
        self.assertEqual(added.original, "")
        self.assertEqual((deleted.original, deleted.modified, deleted.read_only), ("gone\n", "", True))
        self.assertEqual(modified.original, "start\nold\n")
        self.assertEqual(renamed.original, "one\ntwo\nthree\n")
        self.assertTrue(renamed.modified.endswith("four\n"))

    def test_workspace_subdirectory_and_atomic_save(self):
        sub = self.root / "src"
        sub.mkdir()
        file = sub / "run"
        file.write_text("before\n")
        file.chmod(0o751)
        self.commit()
        file.write_text("after\n")
        (self.root / "sibling").write_text("outside")
        repo = Repository.discover(sub)
        self.assertEqual(repo.changes(), [Change("run", "M", 1, 1)])
        inode = file.stat().st_ino
        digest = save(sub, "run", "after\nmore\n", disk_sha256=sha256(b"after\n").hexdigest())
        self.assertNotEqual(inode, file.stat().st_ino)
        self.assertEqual(stat.S_IMODE(file.stat().st_mode), 0o751)
        change, = repo.changes()
        self.assertEqual(change.additions, 2)
        self.assertEqual(repo.preview(change).original, "before\n")
        self.assertEqual(repo.preview(change).modified, "after\nmore\n")
        save(sub, "run", "before\n", disk_sha256=digest)
        self.assertEqual(repo.changes(), [])

    def test_reject_escape_and_symlinks(self):
        outside = self.base / "outside"
        outside.write_text("original")
        (self.root / "link").symlink_to(outside)
        (self.root / "dir").symlink_to(self.base, target_is_directory=True)
        for name in ("../outside", str(outside), "link", "dir/outside"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                save(self.root, name, "bad", disk_sha256=None, overwrite=True)
        self.assertEqual(outside.read_text(), "original")

    def test_binary_invalid_utf8_and_oversized_versions(self):
        (self.root / "old").write_bytes(b"x" * (MAX_PREVIEW_BYTES + 1))
        self.commit()
        (self.root / "old").write_text("small")
        (self.root / "large").write_bytes(b"y" * (MAX_PREVIEW_BYTES + 1))
        (self.root / "binary").write_bytes(b"abc\0def")
        (self.root / "encoding").write_bytes(b"\xff")
        repo = Repository.discover(self.root)
        changes = repo.changes()
        self.assertEqual({c.path for c in changes if c.lines_omitted}, {"old", "large"})
        self.assertTrue(all(c.additions == c.deletions == 0 for c in changes if c.lines_omitted))
        previews = {item.path: repo.preview(item) for item in changes}
        for name, warning in (("old", "512"), ("large", "512"), ("binary", "二进制"),
                              ("encoding", "UTF-8")):
            self.assertTrue(previews[name].read_only)
            self.assertIn(warning, previews[name].warning)
            self.assertEqual(previews[name].modified, "")

    def start_plugin(self, slot=PANEL):
        (self.root / "a").write_text("original")
        self.commit()
        (self.root / "a").write_text("modified")
        (self.root / "src").mkdir()
        (self.root / "src/new").write_text("new")
        self.frames = []
        emitter = patch("main.emit", self.frames.append)
        emitter.start()
        self.addCleanup(emitter.stop)
        self.plugin = WorkspaceDiff()
        self.event("host.init", protocol_version=3, app={"active_workspace_id": "one"},
                   snapshot={"workspaces": [
                       {"id": "one", "name": "测试", "path": str(self.root)},
                       {"id": "two", "name": "子目录", "path": str(self.root / "src")},
                   ]})
        request = self.frames.pop()
        self.assertEqual(request["method"], "app.get_focus_context")
        self.assertEqual(request["params"], {})
        self.plugin.handle({"id": request["id"], "ok": True, "result": {
            "view": "command", "workspace_id": "one", "session_id": None, "runner_ids": [],
        }})
        if slot:
            self.event("ui.slot_state", slot=slot, visible=True)

    def event(self, event, **params):
        self.plugin.handle({"event": event, "params": params})

    def nodes(self, kind):
        rendered = next(f for f in reversed(self.frames) if f.get("event") == "ui.render")
        return [node for node in walk(rendered["params"]["root"]) if node["kind"] == kind]

    def editor_payload(self, **fields):
        editor, = self.nodes("diff_editor")
        return {**editor["payload"], "path": editor["path"], "revision": editor["revision"], **fields}

    def test_panel_tab_actions_and_tree(self):
        self.start_plugin()
        editor, = self.nodes("diff_editor")
        self.assertEqual(editor, {
            "kind": "diff_editor", "key": "workspace-diff-editor", "sync_mode": "reset", "path": "a", "original": "original",
            "modified": "modified", "mode": "unified", "grow": True, "revision": 1,
            "read_only": False, "soft_wrap": False, "save_action_id": "diff.save",
            "change_action_id": "diff.change",
            "payload": {"slot": PANEL, "workspace_id": "one", "repo_id": "", "doc_id": 1},
        })
        self.assertFalse(any(item.get("action_id") == "diff.expand" or item.get("icon") == "maximize-2"
                             for b in self.nodes("button") for item in b.get("menu_items", [])))
        self.assertFalse(any(b.get("action_id") == "diff.panel" for b in self.nodes("button")))
        self.event("ui.action", action_id="diff.expand")
        self.assertEqual(self.plugin.slot, PANEL)
        # 由宿主拖拽/槽位流转切到全宽标签页。
        self.event("ui.slot_state", slot=PANEL, visible=False)
        self.event("ui.slot_state", slot=TAB, visible=True)
        editor, = self.nodes("diff_editor")
        self.assertEqual(editor["mode"], "split")
        self.assertEqual(editor["payload"], {"slot": TAB, "workspace_id": "one", "repo_id": "", "doc_id": 1})
        self.assertTrue(any(b.get("width") == 256 for b in self.nodes("box")))
        self.assertIn("src", [node["value"] for node in self.nodes("text")])
        self.assertFalse(any(b.get("action_id") == "diff.panel" or b.get("icon") == "panel-right"
                             for b in self.nodes("button")))
        self.event("ui.action", action_id="diff.search", payload={"value": "NEW"})
        rows = [b for b in self.nodes("box") if b.get("action_id") == "diff.select"]
        self.assertEqual([row["payload"]["path"] for row in rows], ["src/new"])
        self.event("ui.action", action_id="diff.select", payload=rows[0]["payload"])
        self.event("ui.action", action_id="diff.wrap")
        editor, = self.nodes("diff_editor")
        self.assertTrue(editor["soft_wrap"])
        self.assertEqual(editor["path"], "src/new")
        self.event("ui.action", action_id="diff.panel")
        self.assertEqual(self.plugin.slot, TAB)
        # 由宿主切回右侧面板。
        self.event("ui.slot_state", slot=TAB, visible=False)
        self.event("ui.slot_state", slot=PANEL, visible=True)
        self.assertEqual(self.nodes("diff_editor")[0]["path"], "src/new")

    def test_panel_cursor_and_dirty_actions_follow_shared_editor(self):
        self.start_plugin()
        self.event("ui.action", action_id="diff.wrap")
        editor, = self.nodes("diff_editor")
        self.assertTrue(editor["soft_wrap"])
        self.event("ui.action", action_id="diff.change", payload=self.editor_payload(dirty=True, line=3, column=2))
        self.assertIn("行 3，列 2", [n["value"] for n in self.nodes("text")])
        self.event("ui.action", action_id="diff.change", payload=self.editor_payload(dirty=True, line=4, column=1))
        self.assertEqual(self.frames[-1]["event"], "ui.render_patch")
        self.assertEqual(self.frames[-1]["params"]["node"]["value"], "行 4，列 1")
        for slot in (PANEL, TAB):
            if slot == TAB:
                self.event("ui.slot_state", slot=PANEL, visible=False)
                self.event("ui.slot_state", slot=TAB, visible=True)
                self.assertIn("行 4，列 1", [n["value"] for n in self.nodes("text")])
            self.assertEqual({b["diff_action"]: (b["label"], b["diff_key"]) for b in self.nodes("button")
                              if "diff_action" in b}, {"save": ("保存 ⌘S", editor["key"]),
                                                       "discard": ("放弃", editor["key"])})
        self.event("ui.action", action_id="diff.change", payload=self.editor_payload(dirty=False))
        self.assertFalse(any("diff_action" in b for b in self.nodes("button")))
        self.assertEqual((self.root / "a").read_text(), "modified")

    def test_panel_picker_keeps_filename_and_targets_menu_after_selection(self):
        self.start_plugin()
        folder = self.root / "src/very/long/directory/that/would/hide/the/filename"
        folder.mkdir(parents=True)
        for name in ("one", "two", "Cargo.toml"):
            (folder / name).write_text("new")
        self.event("ui.action", action_id="diff.refresh")
        self.event("ui.action", action_id="diff.picker")
        self.assertTrue(self.nodes("textarea"))
        row = next(n for n in self.nodes("box") if n.get("tooltip", "").endswith("Cargo.toml"))
        self.assertIn("Cargo.toml", [n.get("value") for n in walk(row)])
        self.event("ui.action", action_id=row["action_id"], payload=row["payload"])
        self.assertFalse(self.nodes("scroll"))
        menu, = [b["menu_items"] for b in self.nodes("button") if "menu_items" in b]
        self.assertEqual([item["action_id"] for item in menu],
                         ["diff.wrap", "diff.refresh", "diff.reveal", "diff.open"])
        for item in menu[2:]:
            self.event("ui.action", action_id=item["action_id"], payload=item["payload"])
            self.assertEqual(self.frames[-1]["params"]["path"], str(folder / "Cargo.toml"))

    def test_dirty_debounce_save_and_workspace_switch(self):
        self.start_plugin()
        payload = self.editor_payload()
        self.event("ui.action", action_id="diff.change", payload=dict(payload, dirty=True))
        self.event("core.session_updated", session={"workspace_id": "two", "status": "completed"})
        self.assertIsNone(self.plugin.refresh_at)
        self.event("core.session_updated", session={"workspace_id": "one", "status": "completed"})
        self.assertIsNotNone(self.plugin.refresh_at)
        self.plugin.refresh()
        self.assertTrue(self.nodes("dot"))
        self.assertTrue(self.plugin.hint)
        (self.root / "external").write_text("external")
        self.event("ui.action", action_id="diff.refresh")
        self.assertIn("external", [item.path for item in self.plugin.changes])
        self.assertEqual(self.nodes("diff_editor")[0]["revision"], payload["revision"])
        self.event("ui.action", action_id="diff.save", payload=dict(payload, content="saved\nmore"))
        self.assertEqual((self.root / "a").read_text(), "saved\nmore")
        editor, = self.nodes("diff_editor")
        self.assertEqual(editor["modified"], "saved\nmore")
        self.assertGreater(editor["revision"], payload["revision"])
        self.assertFalse(self.plugin.dirty)
        self.assertEqual(self.plugin.changes[0].additions, 2)
        self.event("ui.action", action_id="diff.change", payload=self.editor_payload(dirty=False))
        self.event("app.focus_changed", view="command", workspace_id="two")
        self.assertEqual(self.nodes("diff_editor")[0]["path"], "new")

    def test_process_toggle_and_non_git_empty_state(self):
        empty = self.base / "empty"
        empty.mkdir()
        frames = [
            {"event": "host.init", "params": {
                "protocol_version": 3, "app": {"active_workspace_id": "test"},
                "snapshot": {"workspaces": [{"id": "test", "path": str(empty)}]},
            }},
            {"id": "focus", "ok": True, "result": {"view": "command", "workspace_id": "test"}},
            {"event": "ui.action", "params": {"source": "header_action", "slot": None, "action_id": "toggle_diff"}},
            {"id": 1, "ok": True, "result": {"right_panel": {"open": False}, "command_tabs": []}},
            {"event": "ui.slot_state", "params": {"slot": PANEL, "visible": True}},
            {"event": "ui.action", "params": {"source": "header_action", "slot": None, "action_id": "toggle_diff"}},
            {"id": 2, "ok": True, "result": {
                "right_panel": {"open": True, "plugin_id": "workspace-diff"}, "command_tabs": [],
            }},
            {"event": "host.shutdown"},
        ]
        result = subprocess.run(
            [sys.executable, "-B", "main.py"], cwd=Path(__file__).resolve().parents[1],
            input="".join(json.dumps(f) + "\n" for f in frames), text=True,
            stdout=subprocess.PIPE, check=True, timeout=5,
        )
        focus, request, rendered, opened, _, closed = map(json.loads, result.stdout.splitlines())
        self.assertEqual(focus, {"id": "focus", "method": "app.get_focus_context", "params": {}})
        self.assertEqual(request["method"], "app.get_state")
        self.assertEqual(rendered["params"]["slot"], PANEL)
        self.assertEqual(opened, {"event": "ui.set_right_panel", "params": {"open": True}})
        self.assertIn("未检测到 Git 仓库", str(rendered["params"]["root"]))
        self.assertEqual(closed, {"event": "ui.set_right_panel", "params": {"open": False}})

    def test_legacy_toggle_uses_host_tab_list_when_local_tab_unknown(self):
        self.start_plugin(slot=None)
        for plugin_id in ("other", "workspace-diff"):
            with self.subTest(plugin_id=plugin_id):
                self.event("ui.action", source="header_action", slot=None, action_id="toggle_diff")
                request = self.frames[-1]
                start = len(self.frames)
                self.plugin.handle({"id": request["id"], "ok": True, "result": {
                    "right_panel": {"open": False},
                    "command_tabs": [{"plugin_id": plugin_id, "active": False}],
                }})
                rendered, *commands = self.frames[start:]
                self.assertEqual(rendered["params"]["slot"], PANEL)
                expected = [{"event": "ui.set_right_panel", "params": {"open": True}}]
                if plugin_id == "workspace-diff":
                    expected.insert(0, {"event": "ui.set_command_tab", "params": {"open": False}})
                self.assertEqual(commands, expected)
                self.assertFalse(self.plugin.tab_open)
                self.event("ui.slot_state", slot=PANEL, visible=False)

    def test_consecutive_saves_and_dirty_after_acknowledgement(self):
        self.start_plugin()
        revision = self.plugin.revision
        payload = self.editor_payload()
        for step, content in enumerate(("original", "second save"), 1):
            self.event("ui.action", action_id="diff.save", payload=self.editor_payload(content=content))
            self.assertEqual((self.root / "a").read_text(), content)
            editor, = self.nodes("diff_editor")
            self.assertEqual(editor["modified"], content)
            self.assertEqual(editor["revision"], revision + step)
            self.assertEqual(editor["sync_mode"], "save_ack")
            self.assertEqual(editor["payload"]["doc_id"], payload["doc_id"])
            self.assertEqual(self.plugin.preview.disk_sha256, sha256(content.encode()).hexdigest())
            self.assertFalse(self.plugin.dirty)
            self.event("ui.action", action_id="diff.change",
                       payload=dict(payload, dirty=True, revision=editor["revision"]))
            self.assertTrue(self.plugin.dirty)

    def test_external_edit_conflict_overwrite_then_reload(self):
        self.start_plugin()
        file = self.root / "a"
        for action, external, draft in (("diff.overwrite", "external", "draft"),
                                        ("diff.reload", "新版本", "")):
            revision = self.plugin.revision
            payload = self.editor_payload()
            self.event("ui.action", action_id="diff.change", payload=dict(payload, dirty=True))
            file.write_text(external)
            self.event("ui.action", action_id="diff.save", payload=dict(payload, content=draft))
            self.assertEqual(file.read_text(), external)
            self.assertTrue(self.plugin.dirty)
            self.assertEqual(self.plugin.pending_conflict_content, draft)
            self.assertEqual(self.nodes("diff_editor")[0]["revision"], revision)
            self.assertIn("文件已被外部修改，已阻止覆盖", [n["value"] for n in self.nodes("text")])
            self.assertTrue({"覆盖保存", "放弃草稿并重载"} <= {b["label"] for b in self.nodes("button")})
            self.event("ui.action", action_id=action, payload=payload)
            mode = "save_ack" if action == "diff.overwrite" else "reset"
            self.assertEqual(self.nodes("diff_editor")[0]["sync_mode"], mode)
            expected = draft if action == "diff.overwrite" else external
            self.assertEqual(file.read_text(), expected)
            self.assertEqual(self.nodes("diff_editor")[0]["modified"], expected)
            self.assertEqual(self.plugin.preview.disk_sha256, sha256(file.read_bytes()).hexdigest())
            self.assertGreater(self.plugin.revision, revision)
            self.assertFalse(self.plugin.dirty)
            self.assertIsNone(self.plugin.pending_conflict_content)

    def test_reload_stays_on_file_restored_to_head(self):
        self.start_plugin()
        (self.root / "a").write_text("original")
        revision = self.plugin.revision
        self.event("ui.action", action_id="diff.save", payload=self.editor_payload(content="draft"))
        self.event("ui.action", action_id="diff.reload", payload=self.editor_payload())
        editor, = self.nodes("diff_editor")
        self.assertEqual((editor["path"], editor["modified"]), ("a", "original"))
        self.assertGreater(editor["revision"], revision)
        self.assertEqual([c.path for c in self.plugin.changes], ["src/new"])

    def test_external_deletion_requires_explicit_overwrite(self):
        self.start_plugin()
        file = self.root / "a"
        file.unlink()
        self.event("ui.action", action_id="diff.save", payload=self.editor_payload(content="recreated"))
        self.assertFalse(file.exists())
        self.assertTrue(self.plugin.dirty)
        self.event("ui.action", action_id="diff.overwrite", payload=self.editor_payload())
        self.assertEqual(file.read_text(), "recreated")
        self.assertFalse(self.plugin.dirty)

    def test_delayed_dirty_and_shared_draft_across_slots(self):
        self.start_plugin()
        self.event("ui.slot_state", slot=PANEL, visible=False)
        self.event("ui.slot_state", slot=TAB, visible=True)
        editor, = self.nodes("diff_editor")
        self.event("ui.slot_state", slot=TAB, visible=False)
        self.event("ui.action", action_id="diff.change", payload=self.editor_payload(dirty=True))
        self.assertTrue(self.plugin.dirty)
        (self.root / "a").write_text("external")
        self.event("ui.slot_state", slot=PANEL, visible=True)
        for source, target in ((PANEL, TAB), (TAB, PANEL)):
            self.event("ui.slot_state", slot=source, visible=False)
            self.event("ui.slot_state", slot=target, visible=True)
            current, = self.nodes("diff_editor")
            self.assertEqual(current["key"], editor["key"])
            self.assertEqual(current["revision"], editor["revision"])
            self.assertEqual(current["modified"], "modified")
            self.assertTrue(self.plugin.dirty)
        self.event("ui.action", action_id="diff.select", payload={"repo_id": "", "path": "src/new"})
        self.assertEqual(self.frames[-1]["params"]["message"], "请先按 ⌘S 保存当前文件")
        self.assertEqual(self.plugin.preview.path, "a")
        self.event("app.focus_changed", view="command", workspace_id="two")
        self.assertEqual(self.plugin.revision, editor["revision"])
        self.assertEqual(self.plugin.hint, "请先按 ⌘S 保存当前文件")

    def test_whitespace_filename_never_reaches_editor(self):
        (self.root / "   ").write_text("space")
        self.start_plugin()
        (self.root / "   ").write_text("updated")
        self.event("ui.action", action_id="diff.refresh")
        self.event("ui.action", action_id="diff.select", payload={"repo_id": "", "path": "   "})
        self.assertFalse(self.nodes("diff_editor"))
        self.assertIn("该文件路径为空白字符，暂不支持预览", [n["value"] for n in self.nodes("text")])

    def test_index_only_differences_and_cached_removal(self):
        file = self.root / "file"
        file.write_text("old\nkept\n")
        self.commit()
        repo = Repository.discover(self.root)
        file.write_text("staged\n")
        self.git("add", "file")
        file.write_text("old\nkept\n")
        self.assertEqual(repo.changes(), [])
        self.git("rm", "-f", "--cached", "file")
        self.assertEqual(repo.changes(), [])
        file.write_text("changed\nkept\nadded\n")
        self.assertEqual(repo.changes(), [Change("file", "M", 2, 1)])
        preview = repo.preview(repo.changes()[0])
        self.assertEqual(preview.original, "old\nkept\n")
        self.assertEqual(preview.modified, file.read_text())

    def test_oversized_untracked_file_skips_line_scan(self):
        with (self.root / "large").open("wb") as stream:
            stream.truncate(MAX_PREVIEW_BYTES + 1)
        with patch.object(Path, "open", side_effect=AssertionError("不应打开大文件")):
            self.assertIsNone(new_lines(self.root, "large"))

    def test_document_identity_blocks_stale_events_even_with_same_path(self):
        self.start_plugin()
        first = self.editor_payload()
        other = self.root / "src/a"
        other.write_text("workspace two")
        self.event("app.focus_changed", view="command", workspace_id="two")
        second = self.editor_payload()
        self.assertEqual(first["path"], second["path"])
        self.assertEqual(second["workspace_id"], "two")
        self.assertGreater(second["doc_id"], first["doc_id"])
        self.assertGreater(second["revision"], first["revision"])
        self.assertEqual(self.nodes("diff_editor")[0]["sync_mode"], "reset")
        for stale in (first, dict(second, workspace_id="one"), dict(second, doc_id=first["doc_id"]),
                      dict(second, path="new"), {"path": "a", "revision": second["revision"]}):
            self.event("ui.action", action_id="diff.change", payload=dict(stale, dirty=True))
            self.event("ui.action", action_id="diff.save", payload=dict(stale, content="stale"))
            self.assertFalse(self.plugin.dirty)
            self.assertEqual(other.read_text(), "workspace two")
            self.assertEqual(self.plugin.revision, second["revision"])
        self.event("ui.action", action_id="diff.refresh")
        refreshed = self.editor_payload()
        self.assertGreater(refreshed["doc_id"], second["doc_id"])
        self.assertGreater(refreshed["revision"], second["revision"])
        self.assertEqual(self.nodes("diff_editor")[0]["sync_mode"], "reset")
        self.event("ui.action", action_id="diff.save", payload=dict(second, content="too late"))
        self.assertEqual(other.read_text(), "workspace two")
        self.event("ui.action", action_id="diff.select", payload={"repo_id": "", "path": "new"})
        self.assertGreater(self.editor_payload()["doc_id"], refreshed["doc_id"])
        self.assertEqual(self.nodes("diff_editor")[0]["sync_mode"], "reset")

    def test_undo_finishes_pending_workspace_switch(self):
        self.start_plugin()
        original = self.editor_payload()
        self.event("ui.action", action_id="diff.change", payload=dict(original, dirty=True))
        self.event("app.focus_changed", view="command", workspace_id="two")
        self.assertEqual(self.plugin.pending_workspace_id, "two")
        self.assertEqual(self.plugin.loaded_workspace_id, "one")
        self.event("ui.action", action_id="diff.change", payload=dict(original, dirty=False))
        editor, = self.nodes("diff_editor")
        self.assertEqual(editor["payload"]["workspace_id"], "two")
        self.assertEqual((editor["path"], editor["sync_mode"]), ("new", "reset"))
        self.assertGreater(editor["revision"], original["revision"])
        self.assertIsNone(self.plugin.pending_workspace_id)
        self.assertEqual(self.plugin.hint, "")
        self.assertEqual((self.root / "a").read_text(), "modified")

    def test_undo_after_continued_editing_requires_current_revision(self):
        self.start_plugin()
        original = self.editor_payload()
        self.event("ui.action", action_id="diff.change", payload=dict(original, dirty=True))
        self.event("app.focus_changed", view="command", workspace_id="two")
        self.event("ui.action", action_id="diff.save", payload=dict(original, content="saved"))
        saved = self.editor_payload()
        self.assertEqual(self.nodes("diff_editor")[0]["sync_mode"], "save_ack")
        self.event("ui.action", action_id="diff.change", payload=dict(saved, dirty=True))
        self.assertIsNone(self.plugin.awaiting_clean_revision)
        self.event("ui.action", action_id="diff.change", payload=dict(original, dirty=False))
        self.assertTrue(self.plugin.dirty)
        self.assertEqual(self.plugin.loaded_workspace_id, "one")
        self.assertEqual(self.plugin.pending_workspace_id, "two")
        self.event("ui.action", action_id="diff.change", payload=dict(saved, dirty=False))
        editor, = self.nodes("diff_editor")
        self.assertEqual(editor["payload"]["workspace_id"], "two")
        self.assertEqual((editor["path"], editor["sync_mode"]), ("new", "reset"))
        self.assertIsNone(self.plugin.pending_workspace_id)
        self.assertEqual(self.plugin.hint, "")
        self.assertEqual((self.root / "a").read_text(), "saved")

    def test_pending_workspace_waits_for_latest_clean_ack(self):
        self.start_plugin()
        original = self.editor_payload()
        self.event("ui.action", action_id="diff.change", payload=dict(original, dirty=True))
        self.event("app.focus_changed", view="command", workspace_id="two")
        self.assertEqual(self.plugin.pending_workspace_id, "two")
        self.event("ui.action", action_id="diff.save", payload=dict(original, content="first"))
        first = self.editor_payload()
        self.assertEqual(first["workspace_id"], "one")
        self.assertEqual(self.nodes("diff_editor")[0]["sync_mode"], "save_ack")
        self.assertEqual(self.plugin.awaiting_clean_revision, first["revision"])
        self.event("ui.action", action_id="diff.change", payload=dict(original, dirty=False))
        self.assertEqual(self.plugin.awaiting_clean_revision, first["revision"])
        self.event("ui.action", action_id="diff.change", payload=dict(first, dirty=True))
        self.assertTrue(self.plugin.dirty)
        self.assertIsNone(self.plugin.awaiting_clean_revision)
        self.assertEqual(self.plugin.loaded_workspace_id, "one")
        self.event("ui.action", action_id="diff.save", payload=dict(first, content="continued"))
        second = self.editor_payload()
        self.assertEqual(second["doc_id"], original["doc_id"])
        self.assertEqual((self.root / "a").read_text(), "continued")
        self.event("ui.action", action_id="diff.change", payload=dict(first, dirty=False))
        self.assertEqual(self.plugin.loaded_workspace_id, "one")
        self.event("ui.action", action_id="diff.change", payload=dict(second, dirty=False))
        self.assertEqual(self.plugin.loaded_workspace_id, "two")
        self.assertIsNone(self.plugin.pending_workspace_id)
        self.assertGreater(self.editor_payload()["revision"], second["revision"])
        self.assertEqual(self.nodes("diff_editor")[0]["sync_mode"], "reset")

    def test_overwrite_captures_live_editor_and_prerenders_ack_before_switch(self):
        self.start_plugin()
        file = self.root / "a"
        file.write_text("external")
        self.event("ui.action", action_id="diff.save", payload=self.editor_payload(content="outdated"))
        button, = [n for n in self.nodes("button") if n.get("action_id") == "diff.overwrite"]
        self.assertEqual(button["include_input_keys"], ["workspace-diff-editor"])
        self.event("ui.action", action_id=button["action_id"],
                   payload={**button["payload"], "inputs": {"workspace-diff-editor": "live draft"}})
        self.assertEqual(file.read_text(), "live draft")
        ack, = self.nodes("diff_editor")
        self.assertEqual(ack["sync_mode"], "save_ack")
        self.assertEqual(ack["modified"], "live draft")
        for source, target in ((PANEL, TAB), (TAB, PANEL)):
            self.event("ui.slot_state", slot=source, visible=False)
            start = len(self.frames)
            self.event("ui.slot_state", slot=target, visible=True)
            frame = self.frames[start]
            self.assertEqual(frame["event"], "ui.render")
            self.assertEqual(frame["params"]["slot"], target)
            editor, = self.nodes("diff_editor")
            self.assertEqual(editor["revision"], ack["revision"])
            self.assertEqual(editor["modified"], "live draft")
            self.assertEqual(editor["sync_mode"], "save_ack")

    def test_ignored_file_removed_from_index_compares_to_head(self):
        file = self.root / "ignored"
        file.write_text("old\nunchanged\n")
        self.commit()
        self.git("rm", "--cached", "ignored")
        (self.root / ".gitignore").write_text("ignored\n")
        repo = Repository.discover(self.root)
        self.assertNotIn("ignored", [c.path for c in repo.changes()])
        file.write_text("updated\nunchanged\nextra\n")
        change, = [c for c in repo.changes() if c.path == "ignored"]
        self.assertEqual(change, Change("ignored", "M", 2, 1))
        self.assertEqual(repo.preview(change).original, "old\nunchanged\n")

    def test_single_workspace_header_opens_popover(self):
        manifest = (Path(__file__).resolve().parents[1] / "plugin.toml").read_text()
        # Python 3.9 不自带 tomllib，完整清单解析与 Schema 校验由 tether-plugins 执行。
        config, header = manifest.split("[[entries.header_actions]]")
        self.assertIn('slots = ["popover", "right_panel", "command_tab", "modal"]', config)
        self.assertIn('popover_size = "lg"', config)
        self.assertIn('popover_header = false', config)
        self.assertIn('panel_header = false', config)
        self.assertIn('right_panel_width = 480', config)
        self.assertIn('name = "代码变更"', config)
        self.assertIn('"focus"', config)
        self.assertIn('scope = "context"', header)
        self.assertIn('requires = ["workspace"]', header)
        self.assertIn('surfaces = ["card", "panel", "tab"]', header)
        self.assertIn('mode = "popover"', header)
        self.assertIn('icon = "file-diff"', header)
        self.assertIn('label = "代码变更"', header)
        self.start_plugin(slot=None)
        self.event("ui.action", source="header_action", slot=POPOVER, action_id="toggle_diff")
        self.assertEqual([f["event"] for f in self.frames], ["ui.render"])
        self.assertEqual(self.frames[0]["params"]["slot"], POPOVER)
        self.assertIsNone(self.plugin.slot)
        self.assertFalse(self.nodes("diff_editor"))
        self.assertFalse(self.nodes("scroll"))
        self.assertIn("2 个文件", [n["value"] for n in self.nodes("text")])
        values = [(n["value"], n.get("tone")) for n in self.nodes("text")]
        self.assertIn(("+2", "success"), values)
        self.assertIn(("−1", "danger"), values)
        first = self.frames[0]["params"]["root"]["children"][0]
        self.assertEqual(next(n["value"] for n in walk(first) if n["kind"] == "text"), "代码变更")
        self.assertTrue(any(n["value"].startswith("repo · ") for n in self.nodes("text")))
        self.assertFalse(any(n.get("action_id") == "overview.toggle" for n in self.nodes("box")))
        buttons = [n for n in walk(first) if n["kind"] == "button"]
        self.assertEqual([n["icon"] for n in buttons], ["refresh-cw", "close"])
        self.assertTrue(all(n["icon_only"] for n in buttons))
        self.assertEqual(buttons, self.nodes("button"))
        self.event("ui.action", action_id=buttons[-1]["action_id"])
        self.assertEqual(self.frames[-1], {"event": "ui.set_popover", "params": {"open": False}})
        self.assertFalse(self.plugin.popover_visible)

    def check_group_modal(self, via_overview):
        group = self.base / "group"
        group.mkdir()
        subprocess.run(["git", "init", "-q"], cwd=group, check=True)
        command_file = self.root / "shared.txt"
        group_file = group / "shared.txt"
        command_file.write_text("command A")
        group_file.write_text("group B")
        self.frames = []
        emitter = patch("main.emit", self.frames.append)
        emitter.start()
        self.addCleanup(emitter.stop)
        self.plugin = WorkspaceDiff()
        workspaces = [dict(id="a", path=str(self.root)), dict(id="b", path=str(group))]
        self.event("host.init", protocol_version=3, app={"active_workspace_id": "a"},
                   snapshot={"workspaces": workspaces})
        self.event("app.focus_changed", view="plugin:owner", workspace_id="b")
        self.plugin.handle({"id": "focus", "ok": True, "result": {"view": "command", "workspace_id": "a"}})
        self.event("ui.slot_state", slot=POPOVER, visible=True)
        if via_overview:
            self.event("ui.action", action_id="overview.tab")
            self.event("ui.slot_state", slot=POPOVER, visible=False)
            self.assertIn({"event": "ui.set_modal", "params": {
                "open": True, "title": "代码变更 · group", "size": "full",
            }}, self.frames)
        else:
            self.event("ui.action", action_id="overview.panel")
            self.assertEqual(self.frames[-1]["params"], {"open": True, "role": "inspector"})
            self.event("ui.slot_state", slot=POPOVER, visible=False)
            self.event("ui.slot_state", slot=PANEL, visible=True)
            # 由宿主左拉升格为全宽弹窗。
            self.event("ui.slot_state", slot=PANEL, visible=False)
        self.event("ui.slot_state", slot=MODAL, visible=True)
        self.assertEqual(self.plugin.slot, MODAL)
        self.assertTrue(self.nodes("scroll")[0]["grow"])
        self.assertTrue(self.nodes("diff_editor")[0]["grow"])
        for action in (None, "diff.refresh"):
            if action:
                self.event("ui.action", action_id=action)
            editor, = self.nodes("diff_editor")
            self.assertEqual(editor["modified"], "group B")
            self.assertEqual(editor["payload"]["workspace_id"], "b")
            self.assertEqual(editor["path"], "shared.txt")
        original = self.editor_payload()
        self.event("ui.action", action_id="diff.change", payload=dict(original, dirty=True))
        self.event("ui.action", action_id="diff.save", payload=dict(original, content="saved B"))
        saved = self.editor_payload(dirty=False)
        if not via_overview:
            self.event("ui.action", action_id="diff.change", payload=saved)
        self.assertEqual(group_file.read_text(), "saved B")
        self.assertEqual(command_file.read_text(), "command A")
        self.assertEqual(self.plugin.loaded_workspace_id, "b")
        self.assertFalse(any(b.get("action_id") == "diff.panel" for b in self.nodes("button")))
        self.assertFalse(any(f.get("event") == "ui.set_command_tab" for f in self.frames))
        self.event("ui.slot_state", slot=MODAL, visible=False)
        self.event("ui.slot_state", slot=PANEL, visible=True)
        if via_overview:
            self.event("ui.action", action_id="diff.change", payload=saved)
            self.assertFalse(self.plugin.draft_protected)
            self.assertEqual(self.editor_payload()["workspace_id"], "b")
        self.event("app.focus_changed", view="plugin:owner", workspace_id="b")
        self.assertEqual(self.nodes("diff_editor")[0]["modified"], "saved B")
        self.event("app.focus_changed", view="plugin:owner", workspace_id="a")
        self.assertEqual(self.nodes("diff_editor")[0]["modified"], "command A")

    def test_group_inspector_expands_and_saves_in_source_repository(self):
        self.check_group_modal(False)

    def test_group_overview_expands_and_saves_in_source_repository(self):
        self.check_group_modal(True)

    def test_bound_tab_rejects_workspace_relocation_and_releases_on_close(self):
        self.start_plugin(slot=None)
        self.event("ui.slot_state", slot=POPOVER, visible=True)
        self.event("ui.action", action_id="overview.tab")
        self.event("ui.slot_state", slot=TAB, visible=True)
        self.event("app.focus_changed", view="command", workspace_id="two")
        original = self.editor_payload()
        self.event("ui.action", action_id="diff.change", payload=dict(original, dirty=True))
        self.event("core.workspace_changed", workspaces=[
            dict(id="one", path=str(self.root / "src")), self.plugin.workspaces["two"],
        ])
        self.event("ui.action", action_id="diff.save", payload=dict(original, content="blocked"))
        self.assertEqual(self.frames[-1]["params"]["tone"], "warning")
        self.assertEqual((self.root / "a").read_text(), "modified")
        self.assertFalse((self.root / "src/a").exists())
        self.event("ui.slot_state", slot=TAB, visible=False)
        self.event("ui.action", action_id="diff.change", payload=dict(original, dirty=False))
        self.event("ui.slot_state", slot=POPOVER, visible=True)
        self.assertEqual(self.plugin.loaded_workspace_id, "two")

    def test_focus_controls_overview_and_panel_independently_of_command(self):
        self.start_plugin(POPOVER)
        self.event("app.focus_changed", view="plugin:agent-group", workspace_id="two")
        self.plugin.refresh()
        self.event("app.changed", app={"active_workspace_id": "one"})
        self.assertEqual(self.plugin.loaded_workspace_id, "two")
        self.assertEqual([item.path for item in self.plugin.changes], ["new"])
        self.assertEqual([b["icon"] for b in self.nodes("button")], ["refresh-cw", "close"])
        self.event("ui.action", slot=POPOVER, action_id="overview.select", payload={"repo_id": "", "path": "new"})
        self.assertEqual(self.frames[-1], {"event": "ui.set_right_panel",
                                          "params": {"open": True, "role": "inspector"}})
        self.assertEqual(self.editor_payload()["workspace_id"], "two")
        self.event("app.focus_changed", view="settings", workspace_id=None)
        self.assertIsNone(self.plugin.workspace)
        self.assertFalse(self.plugin.changes)
        self.assertFalse(self.nodes("diff_editor"))

    def test_removed_draft_workspace_cannot_be_written_or_overwritten(self):
        self.start_plugin()
        original = self.editor_payload()
        self.event("ui.action", action_id="diff.change", payload=dict(original, dirty=True))
        (self.root / "a").write_text("external")
        self.event("ui.action", action_id="diff.save", payload=dict(original, content="draft"))
        self.assertEqual(self.plugin.pending_conflict_content, "draft")
        self.event("app.focus_changed", view="plugin:owner", workspace_id="two")
        self.event("core.workspace_changed", workspaces=[self.plugin.workspaces["two"]])
        for action in ("diff.save", "diff.overwrite"):
            self.event("ui.action", action_id=action, payload=dict(original, content="blocked"))
            self.assertEqual(self.frames[-1]["params"]["tone"], "warning")
            self.assertTrue(self.plugin.draft_protected)
            self.assertEqual(self.plugin.pending_workspace_id, "two")
            self.assertEqual((self.root / "a").read_text(), "external")

    def test_focus_without_workspace_waits_for_clean_ack(self):
        self.start_plugin()
        original = self.editor_payload()
        self.event("ui.action", action_id="diff.change", payload=dict(original, dirty=True))
        self.event("app.focus_changed", view="plugin:agent-group", workspace_id="two")
        self.assertEqual(self.plugin.pending_workspace_id, "two")
        self.event("app.focus_changed", view="plugin:agent-group", workspace_id=None)
        self.assertEqual(self.editor_payload(), original)
        self.event("ui.action", action_id="diff.save", payload=dict(original, content="keep"))
        self.assertEqual(self.plugin.loaded_workspace_id, "one")
        self.event("ui.action", action_id="diff.change", payload=self.editor_payload(dirty=False))
        self.assertIsNone(self.plugin.workspace)
        self.assertFalse(self.nodes("diff_editor"))
        self.assertEqual((self.root / "a").read_text(), "keep")

    def test_popover_refresh_empty_states_and_session_debounce(self):
        self.start_plugin(POPOVER)
        (self.root / "a").write_text("original")
        (self.root / "src/new").unlink()
        self.event("core.session_updated", session={"workspace_id": "two", "status": "completed"})
        self.assertIsNone(self.plugin.refresh_at)
        self.event("core.session_updated", session={"workspace_id": "one", "status": "completed"})
        self.assertIsNotNone(self.plugin.refresh_at)
        self.plugin.refresh()
        labels = {n["value"] for n in self.nodes("text")}
        self.assertTrue({"当前工作区无改动", "+0", "−0"} <= labels)
        self.assertEqual([n["icon"] for n in self.nodes("button")], ["refresh-cw", "close"])
        (self.root / "src/new").write_text("a\nb\nc\n")
        self.event("ui.action", action_id="overview.refresh")
        self.assertIn("+3", [n["value"] for n in self.nodes("text")])
        self.event("app.focus_changed", view="command", workspace_id="two")
        self.assertIsNotNone(self.plugin.refresh_at)
        self.plugin.refresh()
        self.assertTrue(any(n["value"].startswith("src · ") for n in self.nodes("text")))
        self.event("core.workspace_changed", workspaces=[{"id": "two", "path": str(self.base / "missing")}])
        self.assertIn("未检测到 Git 仓库", [n["value"] for n in self.nodes("text")])

    def test_popover_file_prerenders_panel_and_tab_closes_popover(self):
        self.start_plugin(POPOVER)
        row = next(node for node in self.nodes("box")
                   if node.get("action_id") == "overview.select"
                   and node.get("payload") == {"repo_id": "", "path": "src/new"})
        self.event("ui.action", slot=POPOVER, action_id=row["action_id"], payload=row["payload"])
        rendered, opened = self.frames[-2:]
        self.assertEqual(rendered["params"]["slot"], PANEL)
        self.assertEqual(self.nodes("diff_editor")[0]["path"], "src/new")
        self.assertEqual(opened, {"event": "ui.set_right_panel", "params": {"open": True}})
        self.event("ui.slot_state", slot=PANEL, visible=False)
        self.event("ui.slot_state", slot=POPOVER, visible=True)
        self.event("ui.action", slot=POPOVER, action_id="overview.tab")
        rendered, closed, opened = self.frames[-3:]
        self.assertEqual(rendered["params"]["slot"], TAB)
        self.assertEqual(closed, {"event": "ui.set_popover", "params": {"open": False}})
        self.assertEqual(opened["event"], "ui.set_command_tab")
        self.assertTrue(opened["params"]["open"] and opened["params"]["focus"])
        self.assertEqual(self.nodes("diff_editor")[0]["path"], "src/new")

    def test_popover_protects_hidden_draft_across_navigation(self):
        self.start_plugin(TAB)
        before = self.editor_payload()
        self.event("ui.action", action_id="diff.change", payload=dict(before, dirty=True))
        preview = self.plugin.preview
        (self.root / "a").write_text("external\nedit")
        for action in ("overview.select", "overview.panel", "overview.tab"):
            self.event("ui.slot_state", slot=self.plugin.slot, visible=False)
            self.event("ui.slot_state", slot=POPOVER, visible=True)
            self.assertIsNone(self.plugin.slot)
            self.assertIn("有未保存草稿", [n["label"] for n in self.nodes("badge")])
            self.assertTrue(self.nodes("dot"))
            self.assertIn("+3", [n["value"] for n in self.nodes("text")])
            self.event("ui.action", action_id="overview.select", payload={"repo_id": "", "path": "src/new"})
            self.assertEqual(self.frames[-1]["params"]["message"], "请先按 ⌘S 保存当前文件")
            self.assertTrue(self.plugin.popover_visible)
            self.event("ui.action", action_id=action, payload={"repo_id": "", "path": "a"})
            self.assertIs(self.plugin.preview, preview)
            self.assertEqual(self.editor_payload()["revision"], before["revision"])
            self.assertEqual(self.editor_payload()["doc_id"], before["doc_id"])
            self.assertTrue(self.plugin.dirty)
        self.event("ui.slot_state", slot=POPOVER, visible=True)
        self.assertEqual(self.plugin.slot, TAB)
        self.event("app.focus_changed", view="command", workspace_id="two")
        card = next(f["params"]["root"] for f in reversed(self.frames)
                    if f["params"].get("slot") == POPOVER)
        self.assertIn("原工作区有未保存草稿", [n.get("label") for n in walk(card)])
        self.assertIs(self.plugin.preview, preview)
        self.assertEqual(self.plugin.revision, before["revision"])
        self.event("ui.action", slot=POPOVER, action_id="overview.panel")
        rendered, closed, opened = self.frames[-3:]
        self.assertEqual(rendered["params"]["slot"], PANEL)
        self.assertEqual(closed, {"event": "ui.set_command_tab", "params": {"open": False}})
        self.assertEqual(opened, {"event": "ui.set_right_panel", "params": {"open": True}})
        self.assertEqual(self.editor_payload()["revision"], before["revision"])

    def test_popover_closes_background_tab_before_opening_panel(self):
        self.start_plugin(TAB)
        before = self.editor_payload()
        self.event("ui.action", action_id="diff.change", payload=dict(before, dirty=True))
        for action in ("overview.panel", "overview.select"):
            with self.subTest(action=action):
                self.event("ui.slot_state", slot=TAB, visible=False)
                self.event("ui.slot_state", slot=POPOVER, visible=True)
                self.assertIsNone(self.plugin.slot)
                self.assertTrue(self.plugin.tab_open)
                self.event("ui.action", slot=POPOVER, action_id=action, payload={"repo_id": "", "path": "a"})
                rendered, closed, opened = self.frames[-3:]
                self.assertEqual(rendered["event"], "ui.render")
                self.assertEqual(rendered["params"]["slot"], PANEL)
                self.assertEqual(closed, {"event": "ui.set_command_tab", "params": {"open": False}})
                self.assertEqual(opened, {"event": "ui.set_right_panel", "params": {"open": True}})
                self.assertEqual(self.editor_payload(), dict(before, slot=PANEL))
                self.assertTrue(self.plugin.dirty)
                self.assertFalse(self.plugin.tab_open)
                self.event("ui.slot_state", slot=PANEL, visible=False)
                self.event("ui.slot_state", slot=TAB, visible=True)

    def test_popover_marks_omitted_large_file_and_keeps_real_zero_counts(self):
        self.start_plugin(POPOVER)
        (self.root / "large").write_bytes(b"x" * (MAX_PREVIEW_BYTES + 1))
        (self.root / "empty").touch()
        self.event("ui.action", action_id="overview.refresh")
        omitted = [c.path for c in self.plugin.changes if c.lines_omitted]
        self.assertEqual(omitted, ["large"])
        rows = {row["payload"]["path"]: list(walk(row)) for row in self.nodes("box")
                if row.get("action_id") == "overview.select"}
        self.assertIn("大文件", [n.get("label") for n in rows["large"]])
        self.assertFalse({"+0", "−0"} & {n.get("value") for n in rows["large"]})
        self.assertTrue({"+0", "−0"} <= {n.get("value") for n in rows["empty"]})
        self.assertTrue({"行数不含超过 512 KiB 的文件", "+2", "−1"} <=
                        {n["value"] for n in self.nodes("text")})

    def test_git_failure_preserves_dirty_snapshot_and_recovers(self):
        self.start_plugin(POPOVER)
        self.event("ui.action", action_id="overview.panel")
        self.event("ui.action", action_id="diff.change", payload=self.editor_payload(dirty=True))
        self.event("ui.slot_state", slot=PANEL, visible=False)
        preview, revision, changes = self.plugin.preview, self.plugin.revision, self.plugin.changes
        with patch.object(Repository, "changes", side_effect=OSError("Git unavailable")):
            self.event("ui.slot_state", slot=POPOVER, visible=True)
            self.event("core.session_updated", session={"workspace_id": "one", "status": "completed"})
            self.assertIsNotNone(self.plugin.refresh_at)
            self.plugin.refresh()
            self.assertIn("刷新 Git 状态失败，已保留当前编辑", [n["value"] for n in self.nodes("text")])
            self.event("ui.action", action_id="overview.panel")
            self.event("ui.action", action_id="diff.refresh")
            self.assertTrue(self.plugin.dirty)
            self.assertIs(self.plugin.changes, changes)
            self.assertIs(self.plugin.preview, preview)
            self.assertEqual(self.plugin.revision, revision)
        (self.root / "after").write_text("new")
        self.event("ui.action", action_id="diff.refresh")
        self.assertIn("after", [c.path for c in self.plugin.changes])
        self.assertNotIn("失败", self.plugin.hint)
        self.assertEqual(self.plugin.revision, revision)

    def test_failed_discovery_and_post_save_status_do_not_lose_editor(self):
        self.start_plugin()
        before = self.editor_payload()
        snapshot = self.plugin.changes
        with patch.object(Repository, "discover", side_effect=OSError("Git unavailable")):
            self.event("ui.action", action_id="diff.refresh")
        self.assertIs(self.plugin.changes, snapshot)
        self.assertEqual(self.editor_payload(), before)
        with patch.object(Repository, "changes", side_effect=OSError("Git unavailable")):
            self.event("ui.action", action_id="diff.save", payload=dict(before, content="written"))
        self.assertIs(self.plugin.changes, snapshot)
        self.assertEqual(self.nodes("diff_editor")[0]["sync_mode"], "save_ack")
        self.assertEqual((self.root / "a").read_text(), "written")

    def test_popover_uses_shortest_distinct_path_suffix(self):
        self.start_plugin(POPOVER)
        for path in ("src/index.ts", "test/index.ts", "app/a/lib/view.py", "app/b/lib/view.py"):
            target = self.root / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text("content")
        self.event("ui.action", action_id="overview.refresh")
        labels = {n["value"] for n in self.nodes("text")}
        self.assertFalse(self.nodes("scroll"))
        self.assertNotIn("overview.page", [n["action_id"] for n in self.nodes("button")])
        self.assertTrue({"src/index.ts", "test/index.ts", "a/lib/view.py", "b/lib/view.py", "new"} <= labels)

    def test_root_repository_and_its_subdirectory_skip_recursion(self):
        sub = self.root / "src"
        sub.mkdir()
        self.git("init", "-q", "src/child")
        with patch("git_backend.os.walk", side_effect=AssertionError("不应向下扫描")):
            for workspace in (self.root, sub):
                groups = discover_repositories(workspace)
                self.assertEqual(list(groups), [""])
                self.assertEqual(groups[""].repo.workspace, workspace)
                self.assertEqual(groups[""].repo.root, self.root)

    def test_recursive_discovery_limits_worktrees_and_order(self):
        (self.root / "file").write_text("base")
        self.commit()
        worktree = self.base / "services/api"
        self.git("worktree", "add", "--detach", "-q", str(worktree))
        self.assertTrue((worktree / ".git").is_file())
        (worktree / "file").write_text("worktree edit")
        for relative in ("a", "z", "z/inside", "one/two/three/four", "b/c/d/e/f",
                         ".hidden/sub", "vendor/sub", "node_modules/pkg", "build/app", "Pods/lib"):
            self.git("init", "-q", str(self.base / relative))
        (self.base / "z/file").write_text("new")
        (self.base / "loop").symlink_to(self.base, target_is_directory=True)
        (self.base / "alias").symlink_to(worktree, target_is_directory=True)
        groups = discover_repositories(self.base)
        self.assertEqual(list(groups), ["services/api", "z", "a", "one/two/three/four", "repo"])
        api = groups["services/api"]
        self.assertEqual(api.label, "services/api")
        self.assertEqual(api.repo.preview(api.changes[0]).modified, "worktree edit")

    def start_multi(self):
        self.start_plugin(slot=None)
        self.git("init", "-q", str(self.base / "services/api"))
        self.git("init", "-q", str(self.base / "clean"))
        (self.base / "services/api/a").write_text("api")
        self.event("core.workspace_changed", workspaces=[
            dict(id="one", name="项目", path=str(self.base)),
        ])
        self.event("ui.slot_state", slot=POPOVER, visible=True)

    def test_overview_groups_filter_and_direct_selection(self):
        self.start_multi()
        headers = [n for n in self.nodes("box") if n.get("action_id") == "overview.toggle"]
        self.assertEqual([n["payload"]["repo_id"] for n in headers], ["repo", "services/api"])
        self.assertEqual([n["children"][0]["name"] for n in headers], ["chevron-down", "chevron-down"])
        self.assertTrue({"2/3 仓", "+3", "−1"} <= {n["value"] for n in self.nodes("text")})
        self.event("ui.action", action_id="overview.toggle", payload=headers[0]["payload"])
        rows = [n for n in self.nodes("box") if n.get("action_id") == "overview.select"]
        self.assertEqual([n["payload"] for n in rows], [{"repo_id": "services/api", "path": "a"}])
        self.event("ui.action", action_id=rows[0]["action_id"], payload=rows[0]["payload"])
        self.assertEqual(self.frames[-1]["event"], "ui.set_right_panel")
        self.assertEqual(self.nodes("diff_editor")[0]["modified"], "api")
        picker = next(n for n in self.nodes("box") if n.get("action_id") == "diff.picker")
        self.assertIn("services/api · 尚无提交", picker["tooltip"])
        self.assertFalse(self.nodes("scroll"))
        self.assertFalse(self.nodes("select"))
        self.event("ui.action", action_id="diff.picker")
        self.assertEqual([n["label"] for n in self.nodes("select")[0]["options"]],
                         ["全部仓库 (2/3)", "repo", "services/api", "clean"])
        self.assertTrue(self.nodes("textarea"))
        self.assertEqual(self.nodes("segmented")[0]["action_id"], "diff.category")
        self.assertEqual(len([n for n in self.nodes("box") if n.get("action_id") == "diff.select"]), 3)
        self.event("ui.action", action_id="diff.toggle", payload={"repo_id": "repo"})
        self.assertEqual([n["payload"] for n in self.nodes("box") if n.get("action_id") == "diff.select"],
                         [rows[0]["payload"]])
        self.event("ui.action", action_id="diff.search", payload={"value": "API"})
        filtered = [n["payload"] for n in self.nodes("box") if n.get("action_id") == "diff.select"]
        self.assertEqual(filtered, [rows[0]["payload"]])
        self.event("ui.action", action_id="diff.search", payload={"value": ""})
        self.event("ui.action", action_id="diff.filter", payload={"value": "repo"})
        self.event("ui.slot_state", slot=PANEL, visible=False)
        self.event("ui.slot_state", slot=TAB, visible=True)
        self.assertEqual(self.nodes("select")[0]["options"][0]["label"], "全部仓库 (2/3)")
        self.assertEqual([n["payload"]["repo_id"] for n in self.nodes("box")
                          if n.get("action_id") == "diff.select"], ["repo", "repo"])

    def test_same_name_drafts_conflicts_and_system_actions_stay_in_repo(self):
        self.start_multi()
        self.event("ui.action", action_id="overview.panel")
        first = self.editor_payload()
        target = self.base / "services/api/a"
        self.event("ui.action", action_id="diff.select", payload={"repo_id": "services/api", "path": "a"})
        second = self.editor_payload()
        self.assertGreater(second["revision"], first["revision"])
        self.assertEqual(second["repo_id"], "services/api")
        for stale in (first, dict(second, repo_id="repo")):
            self.event("ui.action", action_id="diff.change", payload=dict(stale, dirty=True))
            self.event("ui.action", action_id="diff.save", payload=dict(stale, content="stale"))
        self.assertFalse(self.plugin.dirty)
        self.assertEqual(target.read_text(), "api")
        self.event("ui.action", action_id="diff.change", payload=dict(second, dirty=True))
        self.event("ui.action", action_id="diff.select", payload={"repo_id": "repo", "path": "a"})
        self.assertEqual(self.editor_payload(), second)
        self.event("ui.slot_state", slot=PANEL, visible=False)
        self.event("ui.slot_state", slot=TAB, visible=True)
        for action, event in (("diff.reveal", "app.reveal_in_finder"), ("diff.open", "app.open_path")):
            button = next(n for n in self.nodes("button") if n.get("action_id") == action)
            self.event("ui.action", action_id=action, payload=button["payload"])
            self.assertEqual(self.frames[-1], {"event": event, "params": {"path": str(target)}})
        target.write_text("external")
        self.event("ui.action", action_id="diff.save", payload=dict(second, content="draft"))
        self.assertEqual(target.read_text(), "external")
        self.assertEqual(self.plugin.pending_conflict_content, "draft")
        self.event("ui.action", action_id="diff.overwrite", payload=dict(second, repo_id="repo"))
        self.assertEqual(target.read_text(), "external")
        self.event("ui.action", action_id="diff.overwrite", payload=self.editor_payload())
        self.assertEqual(target.read_text(), "draft")
        self.assertEqual((self.root / "a").read_text(), "modified")
        self.event("ui.action", action_id="diff.change", payload=self.editor_payload(dirty=False))
        self.event("ui.action", action_id="diff.select", payload={"repo_id": "repo", "path": "a"})
        self.assertEqual(self.nodes("diff_editor")[0]["modified"], "modified")

    def test_clean_multi_and_missing_repo_hide_navigation(self):
        self.start_multi()
        (self.base / "services/api/a").unlink()
        (self.root / "a").write_text("original")
        (self.root / "src/new").unlink()
        self.event("ui.action", action_id="overview.refresh")
        self.assertIn("0/3 仓", [n["value"] for n in self.nodes("text")])
        meter = next(n for n in self.nodes("row") if n.get("key") == "wd-meter")
        self.assertEqual(meter["children"], [])
        self.assertIn("3 个仓库均无改动", [n["value"] for n in self.nodes("text")])
        self.assertEqual([n["icon"] for n in self.nodes("button")], ["refresh-cw", "close"])
        empty = self.base / "empty"
        empty.mkdir()
        self.event("core.workspace_changed", workspaces=[dict(id="one", path=str(empty))])
        self.assertIn("未检测到 Git 仓库", [n["value"] for n in self.nodes("text")])
        self.assertEqual([n["icon"] for n in self.nodes("button")], ["refresh-cw", "close"])

    def test_modal_escape_retains_dirty_editor_and_clears_slot(self):
        self.start_plugin(PANEL)
        self.event("app.focus_changed", view="plugin:agent-group", workspace_id="one")
        original = self.editor_payload()
        self.event("ui.action", action_id="diff.change", payload=dict(original, dirty=True))
        self.event("ui.slot_state", slot=PANEL, visible=False)
        self.event("ui.slot_state", slot=MODAL, visible=True)
        self.assertEqual(self.editor_payload(), dict(original, slot=MODAL))
        self.event("ui.slot_state", slot=MODAL, visible=False)
        self.assertIsNone(self.plugin.slot)
        self.assertTrue(self.plugin.draft_protected)
        self.event("ui.slot_state", slot=POPOVER, visible=True)
        self.event("ui.action", action_id="overview.panel")
        self.assertEqual(self.editor_payload(), original)
        self.assertFalse(any(f.get("event") == "ui.set_command_tab" for f in self.frames))

    def test_explicit_expand_rebinds_tab_to_current_focus(self):
        self.start_plugin(TAB)
        self.event("ui.slot_state", slot=POPOVER, visible=True)
        self.event("app.focus_changed", view="command", workspace_id="two")
        self.event("ui.action", action_id="overview.tab")
        self.assertEqual(self.plugin.tab_workspace["id"], "two")
        self.assertEqual(self.editor_payload()["workspace_id"], "two")
        self.assertEqual(self.nodes("diff_editor")[0]["path"], "new")
        self.assertEqual(self.frames[-1]["params"]["title"], "Diff · 子目录")

    def test_clean_tree_keeps_hidden_draft_recoverable_through_panel_and_modal(self):
        self.start_plugin(PANEL)
        self.event("app.focus_changed", view="plugin:agent-group", workspace_id="one")
        original = self.editor_payload()
        self.event("ui.action", action_id="diff.change", payload=dict(original, dirty=True))
        (self.root / "src/new").unlink()
        (self.root / "a").write_text("original")
        for action, slot in (("overview.tab", MODAL), ("overview.panel", PANEL)):
            self.event("ui.slot_state", slot=self.plugin.slot, visible=False)
            self.event("ui.slot_state", slot=POPOVER, visible=True)
            self.assertFalse(self.plugin.changes)
            self.assertIn("有未保存草稿", [n["label"] for n in self.nodes("badge")])
            self.assertIn("overview.panel", [n.get("action_id") for n in self.nodes("badge")])
            self.event("ui.action", action_id=action)
            self.assertEqual(self.plugin.slot, slot)
            self.assertEqual(self.editor_payload(), dict(original, slot=slot))
        self.event("ui.action", action_id="diff.save", payload=dict(original, content="recovered"))
        self.assertEqual((self.root / "a").read_text(), "original")
        overwrite = next(n for n in self.nodes("button") if n.get("action_id") == "diff.overwrite")
        self.event("ui.action", action_id="diff.overwrite", payload=overwrite["payload"])
        self.assertEqual((self.root / "a").read_text(), "recovered")

    def test_clean_tree_keeps_editor_access_until_save_ack(self):
        self.start_plugin()
        (self.root / "src/new").unlink()
        self.event("ui.action", action_id="diff.save", payload=self.editor_payload(content="original"))
        ack = self.editor_payload(dirty=False)
        self.event("ui.slot_state", slot=PANEL, visible=False)
        self.event("ui.slot_state", slot=POPOVER, visible=True)
        self.assertFalse(self.plugin.changes)
        self.assertIn("等待保存确认", [n["label"] for n in self.nodes("badge")])
        self.event("ui.action", action_id="diff.change", payload=ack)
        self.assertEqual([n["action_id"] for n in self.nodes("button")], ["overview.refresh", "overview.close"])

    def test_expand_preserves_pending_workspace_until_clean_ack(self):
        self.start_plugin()
        before = self.editor_payload()
        self.event("ui.action", action_id="diff.change", payload=dict(before, dirty=True))
        self.event("app.focus_changed", view="command", workspace_id="two")
        # 宿主切到标签页后，待切换工作区仍等待当前草稿保存确认。
        self.event("ui.slot_state", slot=PANEL, visible=False)
        self.event("ui.slot_state", slot=TAB, visible=True)
        self.assertEqual(self.plugin.pending_workspace_id, "two")
        self.assertEqual(self.editor_payload(), dict(before, slot=TAB))
        self.event("ui.action", action_id="diff.save", payload=self.editor_payload(content="saved in one"))
        self.assertEqual((self.root / "a").read_text(), "saved in one")
        self.assertEqual(self.editor_payload()["workspace_id"], "one")
        self.event("ui.action", action_id="diff.change", payload=self.editor_payload(dirty=False))
        self.assertEqual(self.plugin.tab_workspace["id"], "two")
        self.assertIsNone(self.plugin.pending_workspace_id)
        self.assertEqual(self.editor_payload()["workspace_id"], "two")
        self.assertEqual(self.editor_payload()["path"], "new")
        self.assertEqual(self.frames[-1]["params"]["title"], "Diff · 子目录")

    def test_system_file_actions_reject_moved_and_removed_workspace(self):
        self.start_multi()
        self.event("ui.action", action_id="overview.tab")
        payload = self.editor_payload()
        self.event("ui.action", action_id="diff.change", payload=dict(payload, dirty=True))
        for workspaces in ([dict(id="one", path=str(self.root))], []):
            self.event("core.workspace_changed", workspaces=workspaces)
            self.frames.clear()
            for action in ("diff.reveal", "diff.open", "diff.save"):
                self.event("ui.action", action_id=action, payload=dict(payload, content="blocked"))
                self.assertEqual(self.frames[-1], {"event": "app.toast", "params": {
                    "tone": "warning", "message": "原工作区已移除或路径已变更，无法操作当前文件",
                }})
            self.assertFalse({"app.reveal_in_finder", "app.open_path"} & {f.get("event") for f in self.frames})
            self.assertEqual((self.root / "a").read_text(), "modified")

    def test_repository_filter_follows_first_result_and_respects_query(self):
        self.start_multi()
        self.event("ui.action", action_id="overview.panel")
        self.event("ui.action", action_id="diff.filter", payload={"value": "services/api"})
        self.assertEqual(self.editor_payload()["repo_id"], "services/api")
        self.assertEqual(self.nodes("diff_editor")[0]["modified"], "api")
        self.event("ui.action", action_id="diff.search", payload={"value": "NEW"})
        self.event("ui.action", action_id="diff.filter", payload={"value": "repo"})
        self.assertEqual(self.editor_payload()["path"], "src/new")
        self.assertEqual(self.editor_payload()["repo_id"], "repo")

    def test_refresh_replaces_disappeared_file_from_filtered_results(self):
        self.start_multi()
        self.event("ui.action", action_id="overview.panel")
        self.event("ui.action", action_id="diff.filter", payload={"value": "services/api"})
        self.assertEqual(self.editor_payload()["path"], "a")
        api = self.base / "services/api"
        (api / "a").unlink()
        (api / "b").write_text("not matched")
        (api / "data").write_text("api data")
        self.event("ui.action", action_id="diff.search", payload={"value": "data"})
        self.event("ui.action", action_id="diff.refresh")
        editor, = self.nodes("diff_editor")
        self.assertEqual(editor["payload"]["repo_id"], "services/api")
        self.assertEqual((editor["path"], editor["modified"]), ("data", "api data"))

    def test_repository_filter_warns_when_preserving_preview_or_draft(self):
        self.start_multi()
        self.event("ui.action", action_id="overview.tab")
        original = self.editor_payload()
        self.event("ui.action", action_id="diff.filter", payload={"value": "clean"})
        self.assertEqual(self.editor_payload(), original)
        self.assertIn("当前文件不在筛选结果中，已保留原文件预览", [n["value"] for n in self.nodes("text")])
        self.event("ui.action", action_id="diff.change", payload=dict(original, dirty=True))
        self.event("ui.action", action_id="diff.filter", payload={"value": "services/api"})
        self.assertEqual(self.editor_payload(), original)
        self.assertIn("当前文件不在筛选结果中，已保留未保存草稿", [n["value"] for n in self.nodes("text")])
        self.event("ui.action", action_id="diff.filter", payload={"value": ""})
        self.assertFalse(any("不在筛选结果" in n["value"] for n in self.nodes("text")))

    def test_sticky_header_action_does_not_reopen_hidden_card(self):
        self.start_plugin(slot=None)
        for mode, slot in (("panel", PANEL), ("tab", TAB)):
            self.event("ui.slot_state", slot=slot, visible=True)
            self.event("ui.surface_changed", entry_id="toggle_diff", mode=mode, visible=True)
            self.frames.clear()
            self.event("ui.action", source="header_action", slot=slot, action_id="toggle_diff")
            self.assertFalse(self.plugin.popover_visible)
            self.assertEqual(self.plugin.slot, slot)
            self.assertEqual(self.frames, [])
            self.event("ui.slot_state", slot=slot, visible=False)

    def test_surface_changed_switches_progressive_modes_without_callbacks(self):
        self.start_plugin(slot=None)
        self.frames.clear()
        self.event("ui.surface_changed", entry_id="other_entry", mode="card", visible=True)
        self.assertEqual(self.frames, [])
        self.event("ui.surface_changed", entry_id="toggle_diff", mode="invalid", visible=True)
        self.assertEqual(self.frames, [])

        for mode, expected_slot in (("card", POPOVER), ("panel", PANEL), ("tab", TAB)):
            start = len(self.frames)
            self.event("ui.surface_changed", entry_id="toggle_diff", mode=mode, visible=True)
            batch = self.frames[start:]
            self.assertEqual(self.plugin.surface_mode, mode)
            self.assertFalse(any(f.get("event", "").startswith("ui.set_") for f in batch))
            rendered_slots = [f["params"]["slot"] for f in batch if f.get("event") == "ui.render"]
            self.assertIn(expected_slot, rendered_slots)
            if mode == "tab":
                self.assertTrue(self.plugin.tab_open)
                self.assertEqual(self.plugin.tab_workspace["id"], "one")

        # 过期形态的 visible=False 不应误清除当前活跃形态，且不得回调宿主打开/关闭。
        self.frames.clear()
        self.event("ui.surface_changed", entry_id="toggle_diff", mode="card", visible=False)
        self.assertEqual(self.plugin.surface_mode, "tab")
        self.assertEqual(self.frames, [])
        self.event("ui.surface_changed", entry_id="toggle_diff", mode="tab", visible=False)
        self.assertIsNone(self.plugin.surface_mode)
        self.assertEqual(self.frames, [])

    def test_card_categories_and_horizontal_pagination(self):
        (self.root / "deleted.txt").write_text("bye\n")
        self.start_plugin(POPOVER)
        (self.root / "deleted.txt").unlink()
        for i in range(10):
            (self.root / f"extra_{i}.py").write_text(f"print({i})\n")
        self.event("ui.action", action_id="overview.refresh")
        self.assertFalse(self.nodes("scroll"))
        seg, = self.nodes("segmented")
        self.assertEqual(seg["action_id"], "overview.category")
        self.assertEqual(seg["selected"], "all")
        self.assertEqual([opt["value"] for opt in seg["options"]], ["all", "modified", "added", "other"])
        self.assertEqual(
            [opt["label"] for opt in seg["options"]],
            ["全部", "修改", "新增", "删改"],
        )
        rows = [n for n in self.nodes("box") if n.get("action_id") == "overview.select"]
        self.assertEqual(len(rows), 7)
        self.assertIn("1/2", [n["value"] for n in self.nodes("text")])
        self.event("ui.action", action_id="overview.page", payload={"delta": 1})
        rows_p2 = [n for n in self.nodes("box") if n.get("action_id") == "overview.select"]
        self.assertEqual(len(rows_p2), 6)
        self.assertEqual({r["payload"]["path"] for r in rows + rows_p2}, {c.path for c in self.plugin.changes})
        self.assertIn("2/2", [n["value"] for n in self.nodes("text")])

        # 越界翻页被钳制在有效范围。
        self.event("ui.action", action_id="overview.page", payload={"delta": 99})
        self.assertEqual(self.plugin.overview_page, 1)

        # 分类切换自动归零页码并过滤文件。
        self.event("ui.action", action_id="overview.category", payload={"value": "added"})
        self.assertEqual(self.plugin.overview_page, 0)
        added_rows = [n for n in self.nodes("box") if n.get("action_id") == "overview.select"]
        self.assertEqual(len(added_rows), 7)
        self.assertIn("1/2", [n["value"] for n in self.nodes("text")])

        self.event("ui.action", action_id="overview.category", payload={"value": "modified"})
        mod_rows = [n for n in self.nodes("box") if n.get("action_id") == "overview.select"]
        self.assertEqual([r["payload"]["path"] for r in mod_rows], ["a"])
        self.assertFalse(any(n.get("key") == "overview-pagination" for n in self.nodes("row")))

        # 恢复删除分类下唯一文件后刷新，自动回退到全部。
        self.event("ui.action", action_id="overview.category", payload={"value": "other"})
        self.assertEqual([r["payload"]["path"] for r in self.nodes("box")
                          if r.get("action_id") == "overview.select"], ["deleted.txt"])
        self.git("checkout", "--", "deleted.txt")
        self.event("ui.action", action_id="overview.refresh")
        self.assertEqual(self.plugin.overview_category, "all")

    def test_navigation_patches_never_ack_or_overwrite_a_pending_revision(self):
        self.start_plugin()
        old = self.editor_payload()
        self.event("ui.action", action_id="diff.change", payload=dict(old, dirty=True, reason="dirty"))
        self.event("app.focus_changed", view="command", workspace_id="two")
        self.event("ui.action", action_id="diff.save", payload=dict(old, content="first"))
        saved = self.editor_payload(dirty=False)
        self.frames.clear()
        for key, value in (("revision", old["revision"]), ("doc_id", 999), ("repo_id", "other"),
                           ("path", "other"), ("workspace_id", "two")):
            self.event("ui.action", action_id="diff.change",
                       payload={**saved, key: value, "reason": "save_ack"})
            self.event("ui.action", action_id="diff.save", payload={**saved, key: value, "content": "stale"})
        self.assertFalse(self.frames)
        self.assertEqual((self.root / "a").read_text(), "first")
        for reason, line, index, expected in [
            ("hunk", 1, None, "3 处变更 ↓"), ("hunk", 18, 2, "2/3 处变更 ↓"),
            ("cursor", 20, None, "3 处变更 ↓"),
        ]:
            self.frames.clear()
            self.event("ui.action", action_id="diff.change",
                       payload=dict(saved, reason=reason, line=line, column=1, hunk_count=3, hunk_index=index))
            self.assertEqual(self.plugin.awaiting_clean_revision, saved["revision"])
            self.assertEqual(self.plugin.loaded_workspace_id, "one")
            self.assertTrue(all(f["event"] == "ui.render_patch" for f in self.frames))
            patches = {f["params"]["key"]: f["params"]["node"] for f in self.frames}
            self.assertEqual(patches["diff-hunk"]["label"], expected)
            self.assertEqual(patches["diff-hunk"]["diff_action"], "next_hunk")
            self.assertEqual(patches["diff-hunk"]["diff_key"], "workspace-diff-editor")
            if line > 1:
                self.assertEqual(patches["diff-cursor"]["value"], f"行 {line}，列 1")
        self.event("ui.action", action_id="diff.change",
                   payload=dict(saved, reason="hunk", hunk_count=0, hunk_index=None))
        self.assertFalse(self.frames[-1]["params"]["node"]["visible"])
        for dirty in (True, False):
            self.event("ui.action", action_id="diff.change", payload=dict(saved, reason="dirty", dirty=dirty))
            self.assertEqual(self.plugin.awaiting_clean_revision, saved["revision"])
            self.assertEqual(self.plugin.loaded_workspace_id, "one")
        self.event("ui.action", action_id="diff.change", payload=dict(saved, reason="save_ack", dirty=True))
        self.assertIsNone(self.plugin.awaiting_clean_revision)
        self.assertTrue(self.plugin.dirty)
        self.assertEqual(self.plugin.loaded_workspace_id, "one")
        self.event("ui.action", action_id="diff.change", payload=dict(saved, reason="dirty"))
        self.assertEqual(self.plugin.loaded_workspace_id, "two")
        self.assertEqual(self.plugin.hunks, (0, None))

    def test_host_driven_inspector_promotion_keeps_draft_and_returns_in_place(self):
        self.start_plugin(PANEL)
        self.event("app.focus_changed", view="plugin:room", workspace_id="one")
        self.event("ui.action", action_id="diff.select", payload={"repo_id": "", "path": "src/new"})
        original = self.editor_payload()
        self.event("ui.action", action_id="diff.change", payload=dict(
            original, reason="dirty", dirty=True, line=4, column=7, hunk_count=2, hunk_index=1))
        (self.root / "src/new").write_text("external")
        with patch("main.discover_repositories", side_effect=AssertionError("槽位迁移不应重读磁盘")):
            for return_to_panel in (True, False):
                self.frames.clear()
                self.event("ui.slot_state", slot=PANEL, visible=False)
                self.event("ui.slot_state", slot=MODAL, visible=True)
                self.event("ui.surface_changed", entry_id="toggle_diff", mode="panel", visible=False)
                self.assertEqual(self.plugin.slot, MODAL)
                self.assertEqual(self.editor_payload(), dict(original, slot=MODAL))
                self.assertEqual([f["event"] for f in self.frames], ["ui.render"])
                self.assertEqual(self.nodes("diff_editor")[0]["modified"], "new")
                self.assertTrue(self.plugin.dirty)
                self.assertEqual(self.plugin.hunks, (2, 1))
                self.assertIn("行 4，列 7", [n["value"] for n in self.nodes("text")])
                self.assertIn("未保存", [n["label"] for n in self.nodes("badge")])
                self.assertFalse(self.plugin.popover_visible or self.plugin.tab_open)
                if return_to_panel:
                    self.assertFalse(any(b.get("action_id") == "diff.panel" for b in self.nodes("button")))
                    self.event("ui.slot_state", slot=MODAL, visible=False)
                    self.event("ui.slot_state", slot=PANEL, visible=True)
                    self.assertEqual(self.editor_payload(), original)
                else:
                    self.event("ui.action", slot=MODAL, action_id="diff.close_modal")
                    self.event("ui.slot_state", slot=MODAL, visible=False)
                    self.assertIsNone(self.plugin.slot)
                    self.assertEqual(self.plugin.focus_view, "plugin:room")
                    self.assertEqual(self.frames[-1], {"event": "ui.set_modal", "params": {"open": False}})
                    self.assertFalse(self.plugin.popover_visible or self.plugin.tab_open)
                    self.assertTrue(self.plugin.dirty)

    def test_dirty_panel_path_tooltip_keeps_branch_and_counts_are_single_line(self):
        self.start_plugin(PANEL)
        self.event("ui.action", action_id="diff.change", payload=self.editor_payload(reason="dirty", dirty=True))
        header, dirty_bar = self.frames[-1]["params"]["root"]["children"][:2]
        self.assertEqual(header["key"], "panel-header")
        self.assertEqual(header["node_style"]["height"], 40)
        self.assertFalse(any(n["kind"] == "divider" for n in self.frames[-1]["params"]["root"]["children"]))
        self.assertTrue(any(n["kind"] == "dot" and n["tone"] == "warning" for n in walk(header)))
        picker = next(n for n in walk(header) if n.get("action_id") == "diff.picker")
        ref = f"repo · {self.plugin.repositories[''].repo.branch}"
        self.assertIn(ref, picker["tooltip"])
        self.assertEqual(dirty_bar["key"], "panel-dirty-bar")
        self.assertEqual(dirty_bar["node_style"]["height"], 34)
        self.assertIn("未保存", [n.get("value") for n in walk(dirty_bar)])
        self.assertEqual([n["label"] for n in walk(dirty_bar) if n.get("diff_action")], ["保存 ⌘S", "放弃"])
        for btn in (n for n in walk(dirty_bar) if n.get("diff_action")):
            self.assertEqual(btn["node_style"]["flex_shrink"], 0)
        counts = [n for n in walk(dirty_bar) if n.get("tone") in ("success", "danger")]
        self.assertEqual([n["value"] for n in counts], ["+1", "−1"])
        for node in counts:
            self.assertEqual(node["node_style"]["flex_shrink"], 0)
            self.assertEqual(node["max_lines"], 1)

    def test_inspector_and_modal_close_only_their_own_slot(self):
        self.start_plugin()
        self.event("app.focus_changed", view="plugin:owner", workspace_id="one")
        self.assertIn("检视", [n["label"] for n in self.nodes("badge")])
        self.assertTrue(self.frames[-1]["params"]["root"]["grow"])
        close = next(b for b in self.nodes("button") if b.get("icon") == "close")
        start = len(self.frames)
        self.event("ui.action", action_id=close["action_id"])
        self.assertEqual(self.frames[start:], [{"event": "ui.set_right_panel", "params": {"open": False}}])
        self.event("ui.slot_state", slot=PANEL, visible=False)
        self.event("ui.slot_state", slot=MODAL, visible=True)
        modal_close = next(b for b in self.nodes("button") if b.get("icon") == "close")
        start = len(self.frames)
        self.event("ui.action", action_id=close["action_id"])
        self.event("ui.action", action_id=modal_close["action_id"])
        self.assertEqual(self.frames[start:], [{"event": "ui.set_modal", "params": {"open": False}}])
        self.event("ui.slot_state", slot=TAB, visible=True)
        self.assertFalse(any(b.get("icon") == "close" for b in self.nodes("button")))

    def test_budget_includes_repeated_and_folded_repo_heads_and_status_rows(self):
        self.start_multi()
        for i in range(12):
            (self.root / f"more{i}").write_text("a\n")
        (self.root / "large").write_bytes(b"x" * (MAX_PREVIEW_BYTES + 1))
        self.event("ui.action", action_id="overview.refresh")
        self.plugin.hint = "请先保存"
        self.plugin.dirty = True
        self.plugin.expanded["services/api"] = False
        self.plugin.render()
        seen = []
        headers = []
        while True:
            root = self.frames[-1]["params"]["root"]
            height = 20 + 18 + 2
            for node in root["children"]:
                if node.get("key") == "overview-files":
                    rows = node["children"]
                    self.assertEqual(rows[0]["action_id"], "overview.toggle")
                    height += LIST_CHROME
                    for n in rows:
                        if n.get("key") == "overview-peek":
                            peek_lines = n["children"]
                            height += PEEK_BASE_HEIGHT + len(peek_lines) * PEEK_LINE_HEIGHT
                        else:
                            height += n.get("height") or n["node_style"]["height"]
                    seen.extend(b["payload"]["path"] for b in walk(node) if b.get("action_id") == "overview.select")
                    headers.extend(n["payload"]["repo_id"] for n in rows if n.get("action_id") == "overview.toggle")
                else:
                    height += _node_vertical_space(node)
            self.assertLessEqual(height, CARD_HEIGHT)
            self.assertFalse(self.nodes("scroll"))
            pager = next(n for n in walk(root["children"][0]) if n.get("key") == "overview-pagination")
            if pager["children"][-1]["disabled"]:
                break
            self.event("ui.action", action_id="overview.page", payload={"delta": 1})
        self.assertGreater(headers.count("repo"), 1)
        self.assertEqual(headers.count("services/api"), 1)
        self.assertEqual(seen, [c.path for c in self.plugin.repositories["repo"].changes])
        meter = next(n for n in self.nodes("row") if n.get("key") == "wd-meter")
        self.assertEqual(meter["node_style"]["height"], 3)
        green, red = [n["node_style"] for n in meter["children"]]
        self.assertEqual((green["bg"], red["bg"]), ("$status.ok", "$status.error"))
        self.assertAlmostEqual(green["flex_grow"] / red["flex_grow"], 15)

    def test_same_directory_in_two_repos_search_and_categories(self):
        self.start_multi()
        other = self.base / "services/api/src"
        other.mkdir()
        (other / "new").write_text("source")
        self.event("ui.action", action_id="overview.refresh")
        self.event("ui.action", action_id="overview.tab")
        def matches():
            return [n["payload"]["repo_id"] for n in self.nodes("box")
                    if n.get("action_id") == "diff.select" and n["payload"]["path"] == "src/new"]
        dirs = [n for n in self.nodes("box") if n.get("action_id") == "diff.directory"
                and n["payload"]["directory"] == "src"]
        self.assertEqual(len(dirs), 2)
        self.event("ui.action", action_id="diff.directory", payload=dirs[0]["payload"])
        self.assertEqual(matches(), ["services/api"])
        self.event("ui.action", action_id="diff.toggle", payload={"repo_id": "services/api"})
        self.assertFalse(matches())
        self.event("ui.action", action_id="diff.search", payload={"value": "SRC/NEW"})
        self.assertEqual(matches(), ["repo", "services/api"])
        self.event("ui.action", action_id="diff.category", payload={"value": "modified"})
        self.assertIn("没有匹配的文件", [n["value"] for n in self.nodes("text")])
        self.event("ui.action", action_id="diff.category", payload={"value": "added"})
        self.assertEqual(matches(), ["repo", "services/api"])
        self.event("ui.action", action_id="diff.search", payload={"value": ""})
        self.assertFalse(matches())

    def test_rename_search_and_split_headers_and_large_guide(self):
        (self.root / "old.py").write_bytes(b"a = 1\r\n")
        self.start_plugin(POPOVER)
        self.git("mv", "old.py", "src/new.py")
        (self.root / "large").write_bytes(b"x" * (MAX_PREVIEW_BYTES + 1))
        self.event("ui.action", action_id="overview.refresh")
        self.assertIn("old.py → new.py", [n["value"] for n in self.nodes("text")])
        self.event("ui.action", action_id="overview.select", payload={"repo_id": "", "path": "src/new.py"})
        self.event("ui.action", action_id="diff.mode", payload={"mode": "split"})
        picker = next(n for n in self.nodes("box") if n.get("action_id") == "diff.picker")
        self.assertIn("old.py → src/new.py", picker["tooltip"])
        self.assertTrue({"HEAD · 只读", "工作区 · 可编辑", "UTF-8 · CRLF · Python"}
                        <= {n["value"] for n in self.nodes("text")})
        self.event("ui.action", action_id="diff.picker")
        self.event("ui.action", action_id="diff.search", payload={"value": "old.py"})
        self.assertEqual([n["payload"]["path"] for n in self.nodes("box")
                          if n.get("action_id") == "diff.select"], ["src/new.py"])
        self.event("ui.action", action_id="diff.select", payload={"repo_id": "", "path": "large"})
        self.assertFalse(self.nodes("diff_editor"))
        self.assertIn("file-code", [n["name"] for n in self.nodes("icon")])
        self.assertTrue({"大文件已省略行级对比", "此文件不计入增删行数"} <= {n["value"] for n in self.nodes("text")})
        self.assertIn("diff.open", [n.get("action_id") for n in self.nodes("button")])

    def test_node_style_schema_semantic_tokens_and_text_styles(self):
        schema_path = Path(__file__).resolve().parents[3] / "schemas/plugin-protocol-v3.schema.json"
        schema = json.loads(schema_path.read_text())
        node_style_props = set(schema["$defs"]["NodeStyle"]["properties"].keys())
        interaction_props = set(schema["$defs"]["InteractionStyle"]["properties"].keys())
        color_tokens = set(schema["$defs"]["ColorRef"]["oneOf"][0]["enum"])
        allowed_styled_kinds = {
            "box", "card", "section", "row", "column", "grid",
            "text", "badge", "button", "stat", "progress", "chart", "vector",
        }

        def check_color(value):
            self.assertIn(value, color_tokens, f"必须使用语义 ColorToken 而非 {value!r}")

        def check_node_style(style: dict):
            self.assertLessEqual(set(style.keys()), node_style_props)
            for key in ("bg", "border_color", "text_color"):
                if key in style and style[key] is not None:
                    check_color(style[key])
            if style.get("gradient"):
                self.assertEqual(set(style["gradient"].keys()), {"from", "to", "angle_deg"})
                check_color(style["gradient"]["from"])
                check_color(style["gradient"]["to"])
            for state in ("hover", "active"):
                if style.get(state):
                    self.assertLessEqual(set(style[state].keys()), interaction_props)
                    for key in ("bg", "border_color", "text_color"):
                        if key in style[state] and style[state][key] is not None:
                            check_color(style[state][key])

        def assert_tree(root: dict):
            styled_count = 0
            for node in walk(root):
                if node["kind"] == "text" and "style" in node:
                    self.assertIsInstance(node["style"], str)
                if "node_style" in node:
                    styled_count += 1
                    self.assertIn(node["kind"], allowed_styled_kinds)
                    check_node_style(node["node_style"])
            self.assertGreater(styled_count, 0)

        self.start_plugin(POPOVER)
        popover_root = next(f["params"]["root"] for f in reversed(self.frames)
                            if f.get("event") == "ui.render" and f["params"]["slot"] == POPOVER)
        assert_tree(popover_root)
        self.assertIn("node_style", popover_root["children"][0])
        card_rows = [n for n in walk(popover_root) if n.get("action_id") == "overview.select"]
        self.assertTrue(all("node_style" in r and "hover" in r["node_style"] for r in card_rows))
        self.assertTrue(all(not r["border"] and "elevation" not in r["node_style"] for r in card_rows))

        self.event("ui.action", action_id="overview.panel")
        self.event("ui.action", action_id="diff.picker")
        panel_root = next(f["params"]["root"] for f in reversed(self.frames)
                          if f.get("event") == "ui.render" and f["params"]["slot"] == PANEL)
        assert_tree(panel_root)
        self.assertIn("node_style", panel_root["children"][0])

        self.event("ui.slot_state", slot=PANEL, visible=False)
        self.event("ui.slot_state", slot=TAB, visible=True)
        tab_root = next(f["params"]["root"] for f in reversed(self.frames)
                        if f.get("event") == "ui.render" and f["params"]["slot"] == TAB)
        assert_tree(tab_root)
        sidebar = next(n for n in walk(tab_root) if n.get("kind") == "box" and n.get("width") == 256)
        self.assertEqual(sidebar["node_style"]["radius"], 14)
        self.assertEqual(sidebar["node_style"]["elevation"], "card")
        self.assertTrue(sidebar["node_style"]["inner_highlight"])
        self.assertFalse(any(c.get("kind") == "divider" for c in tab_root["children"]))
        tab_rows = [n for n in walk(tab_root) if n.get("action_id") == "diff.select"]
        self.assertTrue(all("node_style" in r and "hover" in r["node_style"] for r in tab_rows))

        # 校验冲突横幅仍符合 Schema 与语义 Token。
        (self.root / "a").write_text("external")
        self.event("ui.action", action_id="diff.save", payload=self.editor_payload(content="draft"))
        conflict_root = next(f["params"]["root"] for f in reversed(self.frames)
                             if f.get("event") == "ui.render" and f["params"]["slot"] == TAB)
        assert_tree(conflict_root)

        # 校验微 Diff 展开态也符合 Schema 与语义 Token。
        self.event("ui.slot_state", slot=TAB, visible=False)
        self.event("ui.slot_state", slot=POPOVER, visible=True)
        self.event("ui.action", action_id="overview.peek", payload={"repo_id": "", "path": "a"})
        peek_root = next(f["params"]["root"] for f in reversed(self.frames)
                         if f.get("event") == "ui.render" and f["params"]["slot"] == POPOVER)
        assert_tree(peek_root)
        self.assertTrue(any(n.get("key") == "overview-peek" for n in walk(peek_root)))

    def test_popover_micro_peek_is_lazy_single_cached_and_draft_safe(self):
        self.start_plugin(PANEL)
        # 在右栏制造受保护草稿（且外部修改 + 等待保存确认场景另测）。
        original_editor = self.editor_payload()
        self.event("ui.action", action_id="diff.change", payload=dict(original_editor, dirty=True))
        self.event("ui.slot_state", slot=PANEL, visible=False)

        with patch.object(Repository, "micro_preview", wraps=self.plugin.repositories[""].repo.micro_preview) as spy:
            self.event("ui.slot_state", slot=POPOVER, visible=True)
            # P1-7: 默认零微 Diff 读取。
            self.assertEqual(spy.call_count, 0)
            self.assertFalse(any(n.get("key") == "overview-peek" for n in self.nodes("box")))

            # 展开第一个文件 a。
            self.event("ui.action", action_id="overview.peek", payload={"repo_id": "", "path": "a"})
            self.assertEqual(spy.call_count, 1)
            peeks = [n for n in self.nodes("box") if n.get("key") == "overview-peek"]
            self.assertEqual(len(peeks), 1)
            self.assertEqual(peeks[0]["payload"], {"repo_id": "", "path": "a"})
            self.assertEqual(peeks[0]["action_id"], "overview.select")
            self.assertTrue(any("− original" == c.get("value") for c in peeks[0]["children"]))
            self.assertTrue(any("+ modified" == c.get("value") for c in peeks[0]["children"]))

            # 展开不干扰编辑器文档、草稿与保护状态。
            self.assertEqual(self.plugin.selected_path, "a")
            self.assertEqual(self.plugin.revision, original_editor["revision"])
            self.assertEqual(self.plugin.loaded_doc_id, original_editor["doc_id"])
            self.assertTrue(self.plugin.dirty)
            self.assertTrue(self.plugin.draft_protected)

            # 切换到第二个文件 src/new：单次仅展开 1 个文件，且不切换编辑器文档。
            self.event("ui.action", action_id="overview.peek", payload={"repo_id": "", "path": "src/new"})
            self.assertEqual(spy.call_count, 2)
            peeks = [n for n in self.nodes("box") if n.get("key") == "overview-peek"]
            self.assertEqual(len(peeks), 1)
            self.assertEqual(peeks[0]["payload"], {"repo_id": "", "path": "src/new"})
            self.assertEqual(self.plugin.selected_path, "a")
            self.assertTrue(self.plugin.dirty)

            # 收起再重开命中缓存，不重复读 Git。
            self.event("ui.action", action_id="overview.peek", payload={"repo_id": "", "path": "src/new"})
            self.assertFalse(any(n.get("key") == "overview-peek" for n in self.nodes("box")))
            self.event("ui.action", action_id="overview.peek", payload={"repo_id": "", "path": "a"})
            self.assertEqual(spy.call_count, 2)
            self.assertEqual(len([n for n in self.nodes("box") if n.get("key") == "overview-peek"]), 1)

            # 手动刷新使缓存失效并收起微预览。
            self.event("ui.action", action_id="overview.refresh")
            self.assertEqual(self.plugin.peek_cache, {})
            self.assertIsNone(self.plugin.peek_target)
            self.assertEqual(spy.call_count, 2)
            self.event("ui.action", action_id="overview.peek", payload={"repo_id": "", "path": "a"})
            self.assertEqual(spy.call_count, 3)

            # 保存成功后使缓存失效，即使随后 refresh_changes 失败也不保留旧缓存。
            with patch.object(Repository, "changes", side_effect=OSError("Git down")):
                self.event("ui.action", action_id="diff.save", payload=dict(original_editor, content="saved"))
            self.assertEqual(self.plugin.peek_cache, {})
            self.assertIsNone(self.plugin.peek_target)

            # 等待保存确认期间也可安全展开微预览，不破坏 awaiting_clean_revision。
            self.assertIsNotNone(self.plugin.awaiting_clean_revision)
            self.event("ui.action", action_id="overview.peek", payload={"repo_id": "", "path": "a"})
            self.assertIsNotNone(self.plugin.awaiting_clean_revision)

            # 切换工作区清空缓存。
            self.event("ui.action", action_id="diff.change",
                       payload=dict(original_editor, revision=self.plugin.revision, dirty=False, reason="save_ack"))
            self.event("app.focus_changed", view="command", workspace_id="two")
            self.plugin.refresh()
            self.assertEqual(self.plugin.peek_cache, {})
            self.assertIsNone(self.plugin.peek_target)

    def test_micro_preview_limits_and_edge_cases(self):
        (self.root / "long.txt").write_text("prefix\n")
        (self.root / "deleted.txt").write_text("d1\nd2\nd3\nd4\nd5\n")
        (self.root / "empty_del.txt").write_text("")
        (self.root / "rename_same.txt").write_text("same\n")
        (self.root / "rename_mod.txt").write_text("line1\nold\n")
        (self.root / "old_large.bin").write_bytes(b"h" * (MAX_PREVIEW_BYTES + 1))
        self.commit()

        (self.root / "long.txt").write_text("prefix\n" + "x" * 120 + "\n")
        (self.root / "added.txt").write_text("a1\na2\na3\na4\na5\n")
        self.git("add", "added.txt")
        (self.root / "untracked.txt").write_text("u1\nu2\n")
        (self.root / "empty_new.txt").write_text("")
        (self.root / "deleted.txt").unlink()
        (self.root / "empty_del.txt").unlink()
        self.git("mv", "rename_same.txt", "rename_same_new.txt")
        self.git("mv", "rename_mod.txt", "rename_mod_new.txt")
        (self.root / "rename_mod_new.txt").write_text("line1\nnew\n")
        (self.root / "old_large.bin").write_text("small")
        (self.root / "new_large.bin").write_bytes(b"w" * (MAX_PREVIEW_BYTES + 1))
        (self.root / "binary.bin").write_bytes(b"abc\0def")
        (self.root / "nonutf8.txt").write_bytes(b"\xff\xfe")
        (self.root / "   ").write_text("space")

        repo = Repository.discover(self.root)
        by_path = {c.path: repo.micro_preview(c) for c in repo.changes()}

        self.assertEqual(len(by_path["added.txt"].lines), MAX_PEEK_LINES)
        self.assertEqual(by_path["added.txt"].lines[0], ("add", "a1"))
        self.assertEqual(by_path["untracked.txt"].lines, (("add", "u1"), ("add", "u2")))
        self.assertEqual(by_path["empty_new.txt"].note, "空文件")
        self.assertEqual(len(by_path["deleted.txt"].lines), MAX_PEEK_LINES)
        self.assertEqual(by_path["deleted.txt"].lines[0], ("del", "d1"))
        self.assertEqual(by_path["empty_del.txt"].note, "空文件已删除")
        self.assertEqual(by_path["rename_same_new.txt"].note, "仅重命名，内容无差异")
        self.assertIn(("del", "old"), by_path["rename_mod_new.txt"].lines)
        self.assertIn(("add", "new"), by_path["rename_mod_new.txt"].lines)
        long_add = next(text for kind, text in by_path["long.txt"].lines if kind == "add")
        self.assertEqual(len(long_add), MAX_PEEK_LINE_CHARS)
        self.assertTrue(long_add.endswith("…"))
        self.assertIn("512 KiB", by_path["old_large.bin"].note)
        self.assertIn("512 KiB", by_path["new_large.bin"].note)
        self.assertIn("二进制", by_path["binary.bin"].note)
        self.assertIn("UTF-8", by_path["nonutf8.txt"].note)
        self.assertIn("空白字符", by_path["   "].note)

    def test_micro_preview_unborn_head_and_multi_repo_same_name(self):
        self.start_multi()
        # services/api 尚无 HEAD，且与 repo 有同名文件 a。
        self.event("ui.action", action_id="overview.peek", payload={"repo_id": "services/api", "path": "a"})
        peeks = [n for n in self.nodes("box") if n.get("key") == "overview-peek"]
        self.assertEqual(peeks[0]["payload"], {"repo_id": "services/api", "path": "a"})
        self.assertEqual([c["value"] for c in peeks[0]["children"]], ["+ api"])

        self.event("ui.action", action_id="overview.peek", payload={"repo_id": "repo", "path": "a"})
        peeks = [n for n in self.nodes("box") if n.get("key") == "overview-peek"]
        self.assertEqual(peeks[0]["payload"], {"repo_id": "repo", "path": "a"})
        self.assertIn("− original", [c["value"] for c in peeks[0]["children"]])
        self.assertIn("+ modified", [c["value"] for c in peeks[0]["children"]])
        self.assertEqual(len(self.plugin.peek_cache), 2)

        # 切到右侧栏并筛选仓库会使微预览缓存失效。
        self.event("ui.action", action_id="overview.panel")
        self.event("ui.action", action_id="diff.filter", payload={"value": "services/api"})
        self.assertEqual(self.plugin.peek_cache, {})
        self.assertIsNone(self.plugin.peek_target)

    def test_popover_peek_keeps_last_row_visible_within_height_budget(self):
        self.start_plugin(POPOVER)
        for i in range(6):
            (self.root / f"f{i}.py").write_text("1\n2\n3\n4\n5\n")
        self.event("ui.action", action_id="overview.refresh")
        rows_p1 = [n["payload"]["path"] for n in self.nodes("box") if n.get("action_id") == "overview.select"]
        last_path = rows_p1[-1]
        self.event("ui.action", action_id="overview.peek", payload={"repo_id": "", "path": last_path})
        root = self.frames[-1]["params"]["root"]
        total_height = 20 + 18 + 2
        for node in root["children"]:
            if node.get("key") == "overview-files":
                total_height += LIST_CHROME
                for child in node["children"]:
                    if child.get("key") == "overview-peek":
                        total_height += PEEK_BASE_HEIGHT + len(child["children"]) * PEEK_LINE_HEIGHT
                    else:
                        total_height += child.get("height") or child["node_style"]["height"]
            else:
                total_height += _node_vertical_space(node)
        self.assertLessEqual(total_height, CARD_HEIGHT)
        visible_paths = [n["payload"]["path"] for n in self.nodes("box") if n.get("action_id") == "overview.select"]
        self.assertIn(last_path, visible_paths)
        self.assertTrue(any(n.get("key") == "overview-peek" for n in self.nodes("box")))

    def test_panel_conflict_bar_wraps_and_header_is_single_40px_row(self):
        self.start_plugin(PANEL)
        root = self.frames[-1]["params"]["root"]
        header = root["children"][0]
        self.assertEqual(header["key"], "panel-header")
        self.assertEqual(header["node_style"]["height"], 40)
        self.assertEqual(root["children"][1]["key"], "diff-ceramic-frame")
        self.assertEqual(root["children"][1]["node_style"]["radius"], 14)

        file = self.root / "a"
        file.write_text("external")
        self.event("ui.action", action_id="diff.save", payload=self.editor_payload(content="draft"))
        conflict_root = self.frames[-1]["params"]["root"]
        conflict = conflict_root["children"][1]
        self.assertTrue(conflict["wrap"])
        self.assertEqual(conflict["surface"], "lane")
        self.assertEqual({b["label"] for b in walk(conflict) if b.get("kind") == "button"},
                         {"覆盖保存", "放弃草稿并重载"})
