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

from git_backend import Change, MAX_PREVIEW_BYTES, Repository, new_lines, save
from main import WorkspaceDiff
from ui import PANEL, TAB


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
        previews = {item.path: repo.preview(item) for item in repo.changes()}
        for name, warning in (("old", "512"), ("large", "512"), ("binary", "二进制"),
                              ("encoding", "UTF-8")):
            self.assertTrue(previews[name].read_only)
            self.assertIn(warning, previews[name].warning)
            self.assertEqual(previews[name].modified, "")

    def start_plugin(self):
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
        self.event("ui.slot_state", slot=PANEL, visible=True)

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
            "payload": {"slot": PANEL, "workspace_id": "one", "doc_id": 1},
        })
        self.assertIn("maximize-2", [b["icon"] for b in self.nodes("button")])
        self.event("ui.action", action_id="diff.expand")
        tab, panel = self.frames[-2:]
        self.assertEqual(tab, {"event": "ui.set_command_tab", "params": {
            "open": True, "title": "Diff · 测试", "icon": "file-diff", "badge": "2",
            "badge_tone": "accent", "focus": True,
        }})
        self.assertEqual(panel, {"event": "ui.set_right_panel", "params": {"open": False}})
        self.event("ui.slot_state", slot=TAB, visible=True)
        editor, = self.nodes("diff_editor")
        self.assertEqual(editor["mode"], "split")
        self.assertEqual(editor["payload"], {"slot": TAB, "workspace_id": "one", "doc_id": 1})
        self.assertTrue(any(b.get("width") == 240 for b in self.nodes("box")))
        self.assertIn("src", [node["value"] for node in self.nodes("text")])
        self.event("ui.action", action_id="diff.search", payload={"value": "NEW"})
        rows = [b for b in self.nodes("box") if b.get("action_id") == "diff.select"]
        self.assertEqual([row["payload"]["path"] for row in rows], ["src/new"])
        self.event("ui.action", action_id="diff.select", payload=rows[0]["payload"])
        self.event("ui.action", action_id="diff.wrap")
        editor, = self.nodes("diff_editor")
        self.assertTrue(editor["soft_wrap"])
        self.assertEqual(editor["path"], "src/new")
        self.event("ui.action", action_id="diff.panel")
        self.assertEqual(self.frames[-2:], [
            {"event": "ui.set_command_tab", "params": {"open": False}},
            {"event": "ui.set_right_panel", "params": {"open": True}},
        ])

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
        self.event("app.changed", app={"active_workspace_id": "two"})
        self.assertEqual(self.nodes("diff_editor")[0]["path"], "new")

    def test_process_toggle_and_non_git_empty_state(self):
        frames = [
            {"event": "host.init", "params": {
                "protocol_version": 3, "app": {"active_workspace_id": "test"},
                "snapshot": {"workspaces": [{"id": "test", "path": str(self.base)}]},
            }},
            {"event": "ui.action", "params": {"action_id": "toggle_diff"}},
            {"id": 1, "ok": True, "result": {"right_panel": {"open": False}, "command_tabs": []}},
            {"event": "ui.slot_state", "params": {"slot": PANEL, "visible": True}},
            {"event": "ui.action", "params": {"action_id": "toggle_diff"}},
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
        request, rendered, opened, _, closed = map(json.loads, result.stdout.splitlines())
        self.assertEqual(request["method"], "app.get_state")
        self.assertEqual(opened, {"event": "ui.set_right_panel", "params": {"open": True}})
        self.assertIn("当前工作区不在 Git 仓库中", str(rendered["params"]["root"]))
        self.assertEqual(closed, {"event": "ui.set_right_panel", "params": {"open": False}})

    def test_consecutive_saves_and_dirty_after_acknowledgement(self):
        self.start_plugin()
        revision = self.plugin.revision
        payload = self.editor_payload()
        for step, content in enumerate(("original", "second save"), 1):
            self.event("ui.action", action_id="diff.save", payload=dict(payload, content=content))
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
            self.event("ui.action", action_id=action)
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
        self.event("ui.action", action_id="diff.reload")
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
        self.event("ui.action", action_id="diff.overwrite")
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
        for action, source, target in (("diff.expand", PANEL, TAB), ("diff.panel", TAB, PANEL)):
            self.event("ui.action", action_id=action)
            self.assertEqual(self.frames[-3]["event"], "ui.render")
            self.assertEqual(self.frames[-3]["params"]["slot"], target)
            self.assertEqual([f["event"] for f in self.frames[-2:]],
                             ["ui.set_command_tab", "ui.set_right_panel"])
            self.event("ui.slot_state", slot=source, visible=False)
            self.event("ui.slot_state", slot=target, visible=True)
            current, = self.nodes("diff_editor")
            self.assertEqual(current["key"], editor["key"])
            self.assertEqual(current["revision"], editor["revision"])
            self.assertEqual(current["modified"], "modified")
            self.assertTrue(self.plugin.dirty)
        self.event("ui.action", action_id="diff.select", payload={"path": "src/new"})
        self.assertEqual(self.frames[-1]["params"]["message"], "请先按 ⌘S 保存当前文件")
        self.assertEqual(self.plugin.preview.path, "a")
        self.event("app.changed", app={"active_workspace_id": "two"})
        self.assertEqual(self.plugin.revision, editor["revision"])
        self.assertEqual(self.plugin.hint, "请先按 ⌘S 保存当前文件")

    def test_whitespace_filename_never_reaches_editor(self):
        (self.root / "   ").write_text("space")
        self.start_plugin()
        (self.root / "   ").write_text("updated")
        self.event("ui.action", action_id="diff.refresh")
        self.event("ui.action", action_id="diff.select", payload={"path": "   "})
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
            self.assertEqual(new_lines(self.root, "large"), 0)

    def test_document_identity_blocks_stale_events_even_with_same_path(self):
        self.start_plugin()
        first = self.editor_payload()
        other = self.root / "src/a"
        other.write_text("workspace two")
        self.event("app.changed", app={"active_workspace_id": "two"})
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
        self.event("ui.action", action_id="diff.select", payload={"path": "new"})
        self.assertGreater(self.editor_payload()["doc_id"], refreshed["doc_id"])
        self.assertEqual(self.nodes("diff_editor")[0]["sync_mode"], "reset")

    def test_undo_finishes_pending_workspace_switch(self):
        self.start_plugin()
        original = self.editor_payload()
        self.event("ui.action", action_id="diff.change", payload=dict(original, dirty=True))
        self.event("app.changed", app={"active_workspace_id": "two"})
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
        self.event("app.changed", app={"active_workspace_id": "two"})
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
        self.event("app.changed", app={"active_workspace_id": "two"})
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
        button, = [n for n in self.nodes("button") if n["action_id"] == "diff.overwrite"]
        self.assertEqual(button["include_input_keys"], ["workspace-diff-editor"])
        self.event("ui.action", action_id=button["action_id"],
                   payload={"inputs": {"workspace-diff-editor": "live draft"}})
        self.assertEqual(file.read_text(), "live draft")
        ack, = self.nodes("diff_editor")
        self.assertEqual(ack["sync_mode"], "save_ack")
        self.assertEqual(ack["modified"], "live draft")
        for action, target in (("diff.expand", TAB), ("diff.panel", PANEL)):
            start = len(self.frames)
            self.event("ui.action", action_id=action)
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
