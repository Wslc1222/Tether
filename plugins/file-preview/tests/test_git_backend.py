from __future__ import annotations

import stat
import subprocess
import sys
import tempfile
import unittest
from hashlib import sha256
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from fs_tree import save
from git_backend import (
    Change,
    MAX_PEEK_LINE_CHARS,
    MAX_PEEK_LINES,
    MAX_PREVIEW_BYTES,
    Repository,
    discover_repositories,
    new_lines,
    checked_path,
)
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
        save(sub, file, "after\nmore\n", sha256(b"after\n").hexdigest())
        digest = sha256(file.read_bytes()).hexdigest()
        self.assertNotEqual(inode, file.stat().st_ino)
        self.assertEqual(stat.S_IMODE(file.stat().st_mode), 0o751)
        change, = repo.changes()
        self.assertEqual(change.additions, 2)
        self.assertEqual(repo.preview(change).original, "before\n")
        self.assertEqual(repo.preview(change).modified, "after\nmore\n")
        save(sub, file, "before\n", digest)
        self.assertEqual(repo.changes(), [])

    def test_reject_escape_and_symlinks(self):
        outside = self.base / "outside"
        outside.write_text("original")
        (self.root / "link").symlink_to(outside)
        (self.root / "dir").symlink_to(self.base, target_is_directory=True)
        for name in ("../outside", str(outside), "link", "dir/outside"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                checked_path(self.root, name)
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
        from main import Plugin
        from unittest.mock import patch
        (self.root/"a").write_text("original")
        self.commit()
        (self.root/"a").write_text("modified")
        sub = self.base / "services/api"
        sub.mkdir(parents=True)
        self.git("init","-q",str(sub))
        (sub/"a").write_text("api")
        plugin=Plugin()
        plugin.roots["ws"]=self.base
        plugin.apply_scope(dict(view="command",workspace_id="ws"))
        plugin.git_index()
        plugin.bucket.card_mode="changes"
        for rid,expected in [("services/api",["+ api"]),("repo",["− original","+ modified"])]:
            with patch("main.emit") as emit:
                plugin.handle(dict(event="ui.action",params=dict(action_id="overview.peek",payload=dict(repo_id=rid,path="a"))))
                root=emit.call_args.args[0]["params"]["root"]
            peek=next(n for n in root["children"][1]["children"][-1]["children"] if n.get("key")=="overview-peek")
            self.assertEqual([n["value"] for n in peek["children"]],expected)
            self.assertEqual(peek["payload"]["repo_id"],rid)
