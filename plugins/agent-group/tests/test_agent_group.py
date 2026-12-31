"""智能体群聊插件的存储、编排及宿主协议回归测试。"""

import base64
import hashlib
import io
import json
import re
import sqlite3
import subprocess
import sys
import tempfile
import tomllib
import unittest
from contextlib import closing
from datetime import datetime
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import avatars
import mcp
import ui
from main import DEFAULT_SETTINGS, AgentGroupPlugin
from orchestrator import Orchestrator, Turn, extract_directed_content, parse_mention_levels, parse_mentions
from prompts import build_identity_prompt, build_prompt, build_summary_prompt
from store import SCHEMA, Store


PNG = {
    "media_type": "image/png", "filename": "截图.png", "width": 1, "height": 1,
    "data_base64": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jD1sAAAAASUVORK5CYII=",
}
SPEED_TIERS = [{"id": "default", "label": "标准"}, {"id": "priority", "label": "Fast"}]


class StoreTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.directory = directory.name
        self.store = Store(self.directory)
        self.addCleanup(self.store.close)
        self.group = self.store.create_group("协作组", "workspace", "项目简介")
        self.group_id = self.group["id"]

    def test_split_rollback_preserves_buffer_and_original_dispatch(self):
        store = self.store
        trigger = store.append_message(self.group_id, "user", "你", "@执行者-1 任务")
        old = store.append_message(
            self.group_id, "member", "执行者-1", sender_id="worker", session_id="sid", request_id="rid",
            instance_slot=1, status="streaming", reply_to_msg_id=trigger["id"],
            directed_name="执行者-1", directed_start=0, tool_hint="搜索",
        )
        store.append_message_delta(old["id"], "  ")
        with self.assertRaises(sqlite3.IntegrityError):
            store.split_steer_segment(old["id"], 0, is_empty=True, reply_to_msg_id=-1)
        self.assertEqual(store.get_message(old["id"]), {**old, "content": "  "})
        new_id = store.split_steer_segment(old["id"], 0, is_empty=True, reply_to_msg_id=None)
        self.assertEqual(store.get_message(old["id"])["content"], "  ")
        self.assertIsNone(store.get_message(old["id"])["tool_hint"])
        self.assertEqual(store.visible_message(old["id"])["id"], new_id)
        self.assertEqual(store.count_messages(self.group_id), 2)
        self.assertEqual(store.search_messages(self.group_id, "", sender_type="member"), ([], 0))
        self.assertEqual([m["id"] for m in store.context_messages(self.group_id, "lead", 0)], [trigger["id"]])
        self.assertEqual(store.historical_dispatches(old["topic_id"], "worker", 1, (trigger["id"],)), [
            {"reply_to_msg_id": trigger["id"], "directed_name": "执行者-1", "directed_start": 0},
        ])

    def test_avatar_migration_is_repeatable_and_ids_survive_rename_and_corruption(self):
        mid = self.store.add_member(self.group_id, "成员", "runner")["id"]
        tid = self.store.create_member_template("模版", "runner")["id"]
        directory = Path(self.directory) / "old-avatars"
        directory.mkdir()
        tables = ("groups", "group_members", "member_templates")
        with closing(sqlite3.connect(directory / "groups.db")) as legacy:
            self.store.connection.backup(legacy)
            for table in tables:
                legacy.execute(f"ALTER TABLE {table} DROP COLUMN avatar_json")
        for index in range(3):
            expected_group = "改名" if index else "协作组"
            expected_member = "新名字" if index else "成员"
            with closing(Store(directory)) as store:
                group = store.get_group(self.group_id)
                self.assertEqual(group["avatar"], {"variant": "bauhaus", "seed": f"group:{expected_group}"})
                self.assertEqual(store.list_groups()[0]["avatar"], group["avatar"])
                self.assertEqual(store.get_member(mid)["avatar"], {"variant": "face", "seed": f"member:{expected_member}"})
                self.assertEqual(store.get_member_template(tid)["avatar"]["seed"], "member:模版")
                if not index:
                    store.update_group(self.group_id, name="改名")
                    store.update_member(mid, display_name="新名字")
                    store.create_topic(self.group_id)
                with store.connection:
                    for table in tables:
                        broken = "{" if not index else json.dumps({"file": "a" * 64 + ".png", "seed": "bad", "variant": "pixel"})
                        store.connection.execute(f"UPDATE {table} SET avatar_json=?", (broken,))

    def test_avatar_import_rejects_unavailable_large_and_invalid_inputs(self):
        source = Path(self.directory) / "photo.png"
        with self.assertRaisesRegex(ValueError, "不存在"):
            self.store.import_avatar(source)
        source.write_bytes(b"\x89PNG\r\n\x1a\nnot-a-real-png")
        with patch("avatars.SIPS", "/missing/sips"), self.assertRaisesRegex(ValueError, "sips"):
            self.store.import_avatar(source)
        if Path(avatars.SIPS).exists():
            with self.assertRaisesRegex(ValueError, "解码"):
                self.store.import_avatar(source)
        with source.open("ab") as file:
            file.truncate(10 * 1024 * 1024 + 1)
        with self.assertRaisesRegex(ValueError, "10 MiB"):
            self.store.import_avatar(source)
        self.assertFalse(list((Path(self.directory) / "avatars").glob("*.png")))

    @unittest.skipUnless(Path(avatars.SIPS).exists(), "需要 macOS sips")
    def test_sips_import_is_static_content_addressed_and_only_unreferenced_files_are_removed(self):
        import struct
        import zlib

        def chunk(tag, data):
            return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

        source = Path(self.directory) / "private-photo.png"
        # 横图两边红色、中间绿色，裁剪后仅保留绿色区域。
        row = b"\0" + b"\xff\0\0" * 16 + b"\0\xff\0" * 32 + b"\xff\0\0" * 16
        source.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 64, 32, 8, 2, 0, 0, 0))
                           + chunk(b"tEXt", b"Author\0private metadata")
                           + chunk(b"IDAT", zlib.compress(row * 32)) + chunk(b"IEND", b""))
        managed = Path(self.store.import_avatar(source))
        png = managed.read_bytes()
        self.assertEqual(png[16:24], struct.pack(">II", 256, 256))
        # 对比纯绿方图转码，防止只缩放横图、把两侧红边压进头像。
        square = source.with_name("green.png")
        square.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 32, 32, 8, 2, 0, 0, 0))
                           + chunk(b"IDAT", zlib.compress((b"\0" + b"\0\xff\0" * 32) * 32)) + chunk(b"IEND", b""))
        self.assertEqual(self.store.import_avatar(square), str(managed))
        self.assertEqual(managed.name, hashlib.sha256(png).hexdigest() + ".png")
        self.assertEqual(managed.parent, Path(self.directory).resolve() / "avatars")
        for tag in (b"private metadata", b"eXIf", b"acTL", b"fcTL"):
            self.assertNotIn(tag, png)
        self.assertEqual(self.store.import_avatar(source), str(managed))
        avatar = dict(self.group["avatar"], src=str(managed))
        self.store.update_group(self.group_id, avatar=avatar)
        mid = self.store.add_member(self.group_id, "成员", "runner", avatar=avatar)["id"]
        tid = self.store.create_member_template("模版", "runner", avatar=avatar)["id"]
        self.assertNotIn(str(source), self.store.connection.execute("SELECT avatar_json FROM groups").fetchone()[0])
        self.store.clean_avatars([])
        self.store.update_group(self.group_id, avatar=self.group["avatar"])
        self.store.clean_avatars([])
        self.assertTrue(managed.is_file())
        self.store.remove_member(mid)
        self.store.clean_avatars([])
        self.assertEqual(self.store.get_member_template(tid)["avatar"], avatar)
        self.store.delete_member_template(tid)
        self.store.clean_avatars([{"avatar": avatar}])
        self.assertTrue(managed.is_file())
        self.store.clean_avatars([])
        self.assertFalse(managed.exists())
        self.assertTrue(source.is_file())

    def test_migrate_legacy_topic_order_without_changing_history_or_group_selection(self):
        directory = Path(self.directory) / "old-topics"
        directory.mkdir()
        with closing(sqlite3.connect(directory / "groups.db")) as db:
            db.executescript(SCHEMA.replace("    tab_order INTEGER,", ""))
            db.executescript("""
                ALTER TABLE groups ADD COLUMN active_topic_id TEXT REFERENCES group_topics(id);
                INSERT INTO groups(id,name,workspace_id,active_topic_id,created_at_ms,updated_at_ms)
                    VALUES ('g','旧群','w','b',1,1);
                INSERT INTO group_topics(id,group_id,title,created_at_ms,updated_at_ms)
                    VALUES ('c','g','首项',1,1),('b','g','次项',1,1),('a','g','末项',1,1);
            """)
            self.assertNotIn("tab_order", {row[1] for row in db.execute("PRAGMA table_info(group_topics)")})
        with closing(Store(directory)) as migrated:
            self.assertEqual([t["id"] for t in migrated.list_topics("g", status="active")], ["c", "b", "a"])
            migrated.reorder_topics("g", "a", "c", ["a", "c", "b"])
        with closing(Store(directory)) as reopened:
            self.assertEqual(reopened.get_group("g")["active_topic_id"], "b")
            self.assertEqual([t["id"] for t in reopened.list_topics("g")], ["c", "b", "a"])
            last = reopened.create_topic("g")["id"]
            self.assertEqual([t["id"] for t in reopened.list_topics("g", status="active")], ["a", "c", "b", last])
            self.assertEqual(reopened.connection.execute("PRAGMA foreign_key_check").fetchall(), [])

    def test_legacy_bot_messages_keep_replies_runs_indexes_and_triggers(self):
        directory = Path(self.directory) / "legacy"
        directory.mkdir()
        with closing(sqlite3.connect(directory / "groups.db")) as db:
            db.executescript(SCHEMA.replace("'bot'", "'brain'"))
            db.executescript("""
                INSERT INTO groups(id,name,workspace_id,created_at_ms,updated_at_ms) VALUES ('g','群','w',1,1);
                INSERT INTO group_messages(id,group_id,sender_type,sender_name,content,status,reply_to_msg_id,
                                           created_at_ms,updated_at_ms)
                VALUES (7,'g','brain','Dot','原文','completed',NULL,1,1),
                       (8,'g','user','你','回复','completed',7,2,2);
                INSERT INTO relay_runs(id,group_id,trigger_msg_id,mode,status,created_at_ms,updated_at_ms)
                VALUES ('r','g',7,'targeted','completed',1,1);
                CREATE INDEX sender_lookup ON group_messages(sender_type);
                CREATE TABLE inserted(id INTEGER);
                CREATE TRIGGER track_message AFTER INSERT ON group_messages
                    BEGIN INSERT INTO inserted VALUES (NEW.id); END;
            """)
        with closing(Store(directory)) as migrated:
            db = migrated.connection
            original = migrated.get_message(7)
            self.assertEqual((original["sender_type"], original["sender_name"], original["content"]),
                             ("bot", "Dot", "原文"))
            self.assertEqual(migrated.get_message(8)["reply_to_msg_id"], 7)
            self.assertEqual(migrated.get_run("r")["trigger_msg_id"], 7)
            self.assertEqual(db.execute("PRAGMA foreign_keys").fetchone()[0], 1)
            self.assertFalse(db.execute("PRAGMA foreign_key_check").fetchall())
            self.assertIn("sender_lookup", [row["name"] for row in db.execute("PRAGMA index_list(group_messages)")])
            new = migrated.append_message("g", "bot", "Bot", "继续")
            self.assertEqual(db.execute("SELECT id FROM inserted").fetchone()[0], new["id"])
            with self.assertRaises(sqlite3.IntegrityError):
                migrated.append_message("g", "brain", "Dot", "旧格式")

    def test_legacy_bot_migration_preserves_deleted_message_ids(self):
        directory = Path(self.directory) / "deleted"
        directory.mkdir()
        with closing(sqlite3.connect(directory / "groups.db")) as db:
            db.executescript(SCHEMA.replace("'bot'", "'brain'"))
            db.executescript("""
                INSERT INTO groups(id,name,workspace_id,created_at_ms,updated_at_ms) VALUES ('g','群','w',1,1);
                INSERT INTO group_messages(id,group_id,sender_type,sender_name,content,status,created_at_ms,updated_at_ms)
                VALUES (4,'g','user','你','保留','completed',1,1), (9,'g','brain','Dot','删除','completed',2,2);
                DELETE FROM group_messages WHERE id=9;
            """)
        with closing(Store(directory)) as migrated:
            self.assertEqual(migrated.append_message("g", "bot", "Bot", "继续")["id"], 10)

    def test_wal_reopen_and_message_order(self):
        first = self.store.append_message(self.group_id, "user", "你", "开始")
        second = self.store.append_message(self.group_id, "bot", "Bot", "收到", mentions=["Lead"])
        third = self.store.append_message(self.group_id, "user", "你", "请继续", reply_to_msg_id=second["id"])
        self.assertEqual(self.store.connection.execute("PRAGMA journal_mode").fetchone()[0], "wal")
        reopened = Store(self.directory)
        self.addCleanup(reopened.close)
        self.assertEqual(reopened.get_group(self.group_id)["description"], "项目简介")
        self.assertEqual(reopened.list_messages(self.group_id, after_id=first["id"]), [second, third])
        self.assertEqual(reopened.list_messages(self.group_id, limit=2, latest=True), [second, third])
        self.assertEqual(reopened.list_messages(self.group_id, before_id=third["id"], limit=1), [first])
        another = self.store.create_group("另一个群", "workspace")
        with self.assertRaises(ValueError):
            self.store.append_message(another["id"], "user", "你", "引用", reply_to_msg_id=first["id"])

    def test_history_topic_preview_and_search_offset_skip_separators(self):
        group_id = self.group_id
        first = self.store.append_message(group_id, "user", "你", "旧话题 关键词")
        topic = self.store.create_topic(group_id)
        self.store.append_message(group_id, "system", "系统", "新话题：关键词")
        second = self.store.append_message(group_id, "bot", "Bot", "新话题 关键词")
        topics = self.store.list_topics(group_id)
        self.assertEqual([entry["id"] for entry in topics], [first["topic_id"], topic["id"]])
        summary = self.store.topic_summary(topics[0])
        self.assertEqual((summary["first"], summary["message_count"]), (first, 1))
        for offset, expected in enumerate((second, first)):
            results, total = self.store.search_messages(group_id, "关键词", limit=1, offset=offset)
            self.assertEqual(total, 2)
            self.assertEqual(results[0]["id"], expected["id"])
            self.assertEqual(results[0]["topic_ordinal"], 2 - offset)

    def test_member_name_and_lead_invariants(self):
        first = self.store.add_member(self.group_id, "Coder", "runner", is_lead=True)
        second = self.store.add_member(self.group_id, "验收", "runner", is_lead=True)
        self.assertNotIn("alias", first)
        self.assertEqual(self.store.get_group(self.group_id)["lead_member_id"], second["id"])
        self.assertEqual([member["is_lead"] for member in self.store.list_members(self.group_id)], [0, 1])
        for invalid in ("", "   ", "coder", "All", "a" * 33):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                self.store.add_member(self.group_id, invalid, "runner")
        spaced = self.store.add_member(self.group_id, "agy 规划者", "runner")
        self.assertEqual(spaced["display_name"], "agy 规划者")
        self.store.update_member(first["id"], display_name="CODER", is_lead=True)
        self.store.remove_member(first["id"])
        self.assertIsNone(self.store.get_group(self.group_id)["lead_member_id"])
        self.assertFalse(self.store.get_member(second["id"])["is_lead"])

    def test_member_templates_persist_in_order_without_a_group(self):
        self.assertEqual(self.store.list_member_templates(), [])
        first = self.store.create_member_template(
            " Coder ", " runner ", model="model", thinking_level="high", role_prompt="实现功能",
            is_lead=True, can_edit_files=True, max_concurrency=4,
        )
        second = self.store.create_member_template("验收", "runner")
        self.assertEqual(
            tuple(first[key] for key in ("name", "runner_id", "model", "thinking_level", "role_prompt",
                                         "is_lead", "can_edit_files", "max_concurrency")),
            ("Coder", "runner", "model", "high", "实现功能", 1, 1, 4),
        )
        self.assertLess(first["sort_order"], second["sort_order"])
        with patch("store.now_ms", return_value=first["created_at_ms"] + 1):
            changed = self.store.update_member_template(first["id"], name="CODER", max_concurrency=2)
        self.assertEqual(changed["created_at_ms"], first["created_at_ms"])
        self.assertGreater(changed["updated_at_ms"], first["updated_at_ms"])
        self.store.update_group(self.group_id, archived=True)
        reopened = Store(self.directory)
        self.addCleanup(reopened.close)
        self.assertEqual(reopened.list_member_templates(), [changed, second])
        reopened.delete_member_template(first["id"])
        self.assertIsNone(reopened.get_member_template(first["id"]))
        self.assertEqual(reopened.list_member_templates(), [second])

    def test_member_template_validation_and_case_insensitive_duplicates(self):
        first = self.store.create_member_template("Coder", "runner")
        second = self.store.create_member_template("Reviewer", "runner")
        third = self.store.create_member_template("Équipe", "runner")
        for changes, message in (
            ({"name": " "}, "模版名称须为 1 到 32 个字符"),
            ({"name": "字" * 33}, "模版名称须为 1 到 32 个字符"),
            ({"name": " All "}, "all 为群发保留名称"),
            ({"runner_id": " "}, "执行器不能为空"),
            ({"max_concurrency": 0}, "并发上限须为 1 到 5"),
            ({"max_concurrency": 6}, "并发上限须为 1 到 5"),
            ({"max_concurrency": True}, "并发上限须为 1 到 5"),
            ({"name": " cOdEr "}, "模版 cOdEr 已存在"),
            ({"name": " équipe "}, "模版 équipe 已存在"),
        ):
            with self.subTest(changes=changes):
                with self.assertRaisesRegex(ValueError, message):
                    self.store.create_member_template(**{"name": "新模版", "runner_id": "runner", **changes})
                with self.assertRaisesRegex(ValueError, message):
                    self.store.update_member_template(second["id"], **changes)
        self.assertEqual(self.store.list_member_templates(), [first, second, third])
        self.assertEqual(self.store.update_member_template(third["id"], name="ÉQUIPE")["name"], "ÉQUIPE")

    def test_permission_migration_and_writes_keep_legacy_flag_in_sync(self):
        group_id = self.store.create_group("研发", "ws")["id"]
        members = [self.store.add_member(group_id, name, "runner", can_edit_files=editable)
                   for name, editable in (("只读成员", False), ("可写成员", True))]
        templates = [self.store.create_member_template(name, "runner", can_edit_files=editable)
                     for name, editable in (("只读模版", False), ("可写模版", True))]
        with self.store.connection:
            for table in ("group_members", "member_templates"):
                self.store.connection.execute(f"ALTER TABLE {table} DROP COLUMN permission_mode")
        with closing(Store(self.directory)) as migrated:
            for records, get, update, create in (
                (members, migrated.get_member, migrated.update_member, lambda **kwargs: migrated.add_member(
                    group_id, "新成员", "runner", **kwargs)),
                (templates, migrated.get_member_template, migrated.update_member_template,
                 lambda **kwargs: migrated.create_member_template("新模版", "runner", **kwargs)),
            ):
                read_only, writable = (get(record["id"]) for record in records)
                self.assertEqual((read_only["permission_mode"], read_only["can_edit_files"]), ("read_only", 0))
                self.assertEqual((writable["permission_mode"], writable["can_edit_files"]), (None, 1))
                with self.assertRaisesRegex(ValueError, "执行权限无效"):
                    create(permission_mode="global")
                with self.assertRaisesRegex(ValueError, "执行权限无效"):
                    update(writable["id"], permission_mode="invalid")
                fresh = create(can_edit_files=False, permission_mode=None)
                self.assertEqual((fresh["permission_mode"], fresh["can_edit_files"]), (None, 1))
                for mode in ("cli_default", "auto_execute", "full_access"):
                    saved = update(writable["id"], permission_mode=mode, can_edit_files=False)
                    self.assertEqual((saved["permission_mode"], saved["can_edit_files"]), (mode, 1))
                legacy = update(writable["id"], can_edit_files=False)
                self.assertEqual((legacy["permission_mode"], legacy["can_edit_files"]), ("read_only", 0))
                cleared = update(read_only["id"], permission_mode=None)
                self.assertEqual((cleared["permission_mode"], cleared["can_edit_files"]), (None, 1))
        with closing(Store(self.directory)) as reopened:
            self.assertIsNone(reopened.get_member(members[0]["id"])["permission_mode"])
            self.assertIsNone(reopened.get_member_template(templates[0]["id"])["permission_mode"])

    def test_lead_activity_migration_uses_completed_messages_once(self):
        store = self.store
        gid = self.group_id
        mid = store.add_member(gid, "规划", "runner", is_lead=True)["id"]
        other = store.create_group("无 Lead", "workspace")
        worker = store.add_member(other["id"], "开发", "runner")
        with patch("store.now_ms", return_value=2000):
            store.append_message(gid, "member", "规划", sender_id=mid, images=[PNG])
        with patch("store.now_ms", return_value=3000):
            for whitespace in ("  ", "\n\t", "\r\n\u3000\u00a0\u2003"):
                store.append_message(gid, "member", "规划", whitespace, sender_id=mid)
            store.append_message(gid, "member", "规划", "失败", status="failed", sender_id=mid)
            store.append_message(other["id"], "member", "开发", "完成", sender_id=worker["id"])
        directory = Path(self.directory) / "legacy"
        directory.mkdir()
        with closing(sqlite3.connect(directory / "groups.db")) as legacy:
            store.connection.backup(legacy)
            legacy.execute("ALTER TABLE groups DROP COLUMN lead_activity_at_ms")
        with closing(Store(directory)) as migrated:
            self.assertEqual(dict(migrated.connection.execute("SELECT id, lead_activity_at_ms FROM groups")),
                             {gid: 2000, other["id"]: other["created_at_ms"]})
            self.assertNotIn("lead_activity_at_ms", migrated.get_group(gid))
            self.assertTrue(all("lead_activity_at_ms" not in group for group in migrated.list_groups()))
            migrated.bump_group_lead_activity(gid, ts=other["created_at_ms"] + 10)
        with closing(Store(directory)) as reopened:
            self.assertEqual(reopened.connection.execute(
                "SELECT lead_activity_at_ms FROM groups WHERE id = ?", (gid,),
            ).fetchone()[0], other["created_at_ms"] + 10)

    def test_clear_migrates_existing_bindings_and_rolls_back_all_slots_on_failure(self):
        mid = self.store.add_member(self.group_id, "开发", "runner", max_concurrency=2)["id"]
        for slot in (1, 2):
            instance = self.store.get_or_create_instance(mid, slot)
            self.store.update_instance(instance["id"], session_id=f"s{slot}")
        for column in ("skip_history_restore", "reset_boundary_json"):
            self.store.connection.execute(f"ALTER TABLE topic_member_sessions DROP COLUMN {column}")
        with closing(Store(self.directory)) as migrated:
            self.assertIs(migrated.member_for_session("s1")["skip_history_restore"], False)
            migrated.connection.execute("""
                CREATE TEMP TRIGGER fail_second BEFORE UPDATE ON topic_member_sessions
                WHEN OLD.slot_index = 2 BEGIN SELECT RAISE(ABORT, 'second'); END
            """)
            with self.assertRaisesRegex(sqlite3.IntegrityError, "second"):
                migrated.clear_member_sessions(self.group_id, self.group["topic_id"], [(mid, 1, 1), (mid, 2, 2)])
            for slot in (1, 2):
                self.assertEqual(migrated.get_execution(mid, slot)["session_id"], f"s{slot}")

    def test_reset_keeps_original_session_and_summary(self):
        member = self.store.add_member(self.group_id, "开发", "runner")
        self.store.update_member(member["id"], session_id="original", prompt_seeded=True)
        self.store.update_member(member["id"], delegated_thinking_level="medium")
        message = self.store.append_message(
            self.group_id, "member", "开发", "已完成设计", sender_id=member["id"], session_id="original",
        )
        self.assertEqual(self.store.session_tags(), {"original": {"group_id": self.group_id, "topic_id": message["topic_id"], "label": "协作组 · 开发", "is_lead": False}})
        updated = self.store.reset_member_session(member["id"], "设计已完成", message["id"])
        self.assertIsNone(updated["session_id"])
        self.assertIsNone(updated["delegated_thinking_level"])
        self.assertFalse(updated["prompt_seeded"])
        self.assertEqual(updated["last_seen_msg_id"], message["id"])
        self.assertEqual(self.store.get_group(self.group_id)["summary"], "设计已完成")
        self.assertEqual(self.store.get_message(message["id"])["session_id"], "original")
        self.assertEqual(self.store.group_session_ids(self.group_id), {"original"})
        self.assertEqual(self.store.session_tags(), {})

    def test_legacy_database_migrates_delegation_and_moves_it_with_the_session(self):
        member = self.store.add_member(self.group_id, "开发", "runner")
        self.store.update_member(member["id"], session_id="开发会话")
        template = self.store.create_member_template("旧模版", "runner")
        with self.store.connection:
            for table in ("group_members", "member_instances"):
                self.store.connection.execute(f"ALTER TABLE {table} DROP COLUMN delegated_thinking_level")
        with closing(Store(self.directory)) as migrated:
            legacy = migrated.get_member(member["id"])
            self.assertEqual((legacy["thinking_level"], legacy["delegated_thinking_level"]), (None, None))
            self.assertIsNone(migrated.get_member_template(template["id"])["thinking_level"])
            migrated.update_member(member["id"], delegated_thinking_level="medium")
            multi = migrated.update_member(member["id"], max_concurrency=2)
            self.assertIsNone(multi["delegated_thinking_level"])
            first = migrated.get_execution(member["id"], 1)
            second = migrated.get_or_create_instance(member["id"], 2)
            self.assertEqual((first["session_id"], first["delegated_thinking_level"]), ("开发会话", "medium"))
            self.assertIsNone(second["delegated_thinking_level"])
            single = migrated.update_member(member["id"], max_concurrency=1)
            self.assertEqual((single["session_id"], single["delegated_thinking_level"]), ("开发会话", "medium"))
            migrated.create_topic(self.group_id)
            single = migrated.get_member(member["id"])
            self.assertEqual((single["session_id"], single["delegated_thinking_level"]), (None, None))

    def test_legacy_topic_boundaries_preserve_history_and_restore_sessions(self):
        with tempfile.TemporaryDirectory() as directory:
            with closing(sqlite3.connect(Path(directory) / "groups.db")) as legacy, legacy:
                legacy.executescript(SCHEMA.split("CREATE TABLE IF NOT EXISTS group_topics")[0])
                legacy.execute(
                    """INSERT INTO groups (id, name, workspace_id, lead_member_id, summary, summary_until_msg_id,
                                           topic_start_msg_id, unread_count, created_at_ms, updated_at_ms)
                       VALUES ('legacy', '旧群', 'ws', 'lead', '当前摘要', 10, 9, 3, 1, 12)""",
                )
                legacy.executemany(
                    """INSERT INTO group_members (id, group_id, display_name, runner_id, color_tone, is_lead,
                                                  max_concurrency, sort_order, created_at_ms, session_id,
                                                  last_seen_msg_id, prompt_seeded, identity_prompt_hash,
                                                  delegated_thinking_level)
                       VALUES (?, 'legacy', ?, 'runner', 'info', ?, ?, ?, 1, ?, ?, ?, ?, ?)""",
                    [
                        ("lead", "Lead", 1, 1, 1, "current-lead", 11, 1, "lead-hash", "medium"),
                        ("worker", "执行", 0, 2, 2, None, 0, 0, None, None),
                    ],
                )
                legacy.execute(
                    """INSERT INTO member_instances (id, member_id, group_id, slot_index, session_id,
                                                      last_seen_msg_id, prompt_seeded, identity_prompt_hash,
                                                      delegated_thinking_level, created_at_ms)
                       VALUES ('current-slot', 'worker', 'legacy', 2, 'current-worker', 12, 1,
                               'slot-hash', 'high', 9)""",
                )
                legacy.executemany(
                    """INSERT INTO group_messages (id, group_id, sender_type, sender_id, sender_name, content,
                                                   instance_slot, session_id, status, created_at_ms, updated_at_ms)
                       VALUES (?, 'legacy', ?, ?, ?, ?, ?, ?, 'completed', ?, ?)""",
                    [(row[0], *row[1:], row[0], row[0]) for row in [
                        (1, "user", None, "你", "旧话题甲", None, None),
                        (2, "member", "lead", "Lead-1", "甲的结论", 1, "old-lead"),
                        (3, "member", "worker", "执行", "可用于恢复的旧结果", None, "expired-worker"),
                        (4, "member", "worker", "执行-2", "历史中重复的会话", 2, "current-worker"),
                        (5, "system", None, "系统", "新话题：第二段", None, None),
                        (6, "user", None, "你", "旧话题乙", None, None),
                        (7, "member", "worker", "执行-1", "更早绑定", 1, "earlier-worker"),
                        (8, "member", "worker", "执行-1", "最新绑定", 1, "old-worker"),
                        (9, "system", None, "系统", "开启新话题", None, None),
                        (10, "user", None, "你", "当前话题丙", None, None),
                        (11, "member", "lead", "Lead", "丙的结论", None, "current-lead"),
                        (12, "member", "worker", "执行-2", "当前执行结果", 2, "current-worker"),
                    ]],
                )
                legacy.executemany(
                    """INSERT INTO relay_runs (id, group_id, trigger_msg_id, mode, status,
                                               created_at_ms, updated_at_ms)
                       VALUES (?, 'legacy', ?, 'targeted', 'completed', ?, ?)""",
                    [("run-a", 1, 1, 2), ("run-b", 6, 6, 8), ("run-c", 10, 10, 12)],
                )
            with closing(Store(directory)) as store:
                topics = store.list_topics("legacy")
                first, second, active = (topic["id"] for topic in topics)
                self.assertEqual(
                    [(topic["title"], topic["status"]) for topic in topics],
                    [("旧话题甲", "archived"), ("旧话题乙", "archived"), ("当前话题丙", "active")],
                )
                group = store.get_group("legacy")
                self.assertEqual(group["active_topic_id"], active)
                self.assertEqual((group["summary"], group["summary_until_msg_id"], group["unread_count"]),
                                 ("当前摘要", 10, 3))
                self.assertEqual([row["topic_id"] for row in store.list_messages("legacy")],
                                 [first] * 4 + [second] * 4 + [active] * 4)
                self.assertEqual([run["topic_id"] for run in store.list_runs("legacy")], [first, second, active])
                self.assertEqual(store.session_bindings, {
                    "current-lead": (active, "lead", None), "current-worker": (active, "worker", 2),
                    "old-lead": (first, "lead", None), "expired-worker": (first, "worker", 1),
                    "old-worker": (second, "worker", 1),
                })
                for sid, cursor, digest, level in (("current-lead", 11, "lead-hash", "medium"),
                                                   ("current-worker", 12, "slot-hash", "high")):
                    execution = store.member_for_session(sid)
                    self.assertEqual((execution["last_seen_msg_id"], execution["prompt_seeded"],
                                      execution["identity_prompt_hash"], execution["delegated_thinking_level"]),
                                     (cursor, 1, digest, level))
                with closing(Store(directory)) as reopened:
                    self.assertEqual(reopened.list_topics("legacy"), topics)
                    self.assertEqual(reopened.session_bindings, store.session_bindings)

                host = RelayHost(store)
                host.sessions = {sid: {"id": sid, "status": "idle"}
                                 for sid in store.session_bindings if sid != "expired-worker"}
                relay = Orchestrator(host)
                relay.initialize()
                self.assertNotIn("expired-worker", store.session_bindings)
                self.assertEqual(store.get_execution("worker", 1, topic_id=first)["last_seen_msg_id"], 0)
                store.reopen_topic("legacy", first)
                relay.post_message("legacy", "请 Lead 继续")
                reused, accepted = host.take("core.send_prompt")
                self.assertEqual(reused["session_id"], "old-lead")
                self.assertNotIn("[恢复话题历史]", reused["prompt"])
                accepted(True, {"request_id": "lead-request"}, None)
                relay.post_message("legacy", "@执行-1 接着处理")
                _, created = host.take("core.create_session")
                created(True, {"id": "restored-worker"}, None)
                restored, _ = host.take("core.send_prompt")
                self.assertIn("[恢复话题历史]", restored["prompt"])
                self.assertIn("可用于恢复的旧结果", restored["prompt"])
                self.assertNotIn("当前执行结果", restored["prompt"])
                self.assertEqual(store.session_bindings["restored-worker"], (first, "worker", 1))

    def test_unread_archive_and_restart_recovery(self):
        trigger = self.store.append_message(self.group_id, "user", "你", "开始")
        active = self.store.create_run(self.group_id, trigger["id"], "targeted")
        paused = self.store.create_run(self.group_id, trigger["id"], "targeted")
        self.store.update_run(paused["id"], status="paused_by_control", pending_queue=["member"])
        streaming = self.store.append_message(
            self.group_id, "member", "开发", content="部分回复", status="streaming", tool_hint="读取文件",
        )
        self.store.recover()
        self.assertEqual(self.store.get_run(active["id"])["status"], "stopped")
        self.assertEqual(self.store.get_run(paused["id"])["pending_queue"], [])
        self.assertEqual(self.store.get_run(paused["id"])["status"], "stopped")
        recovered = self.store.get_message(streaming["id"])
        self.assertEqual((recovered["status"], recovered["content"], recovered["tool_hint"]), ("failed", "部分回复", None))
        self.store.add_unread(self.group_id)
        self.store.add_unread(self.group_id)
        self.assertEqual(self.store.get_group(self.group_id)["unread_count"], 2)
        self.store.mark_read(self.group_id)
        self.assertEqual(self.store.get_group(self.group_id)["unread_count"], 0)
        self.store.update_group(self.group_id, archived=True)
        self.assertEqual(self.store.list_groups(), [])
        self.assertEqual(self.store.list_groups(include_archived=True)[0]["id"], self.group_id)

    def test_context_skips_own_and_nonfinal_replies_and_preserves_late_completion(self):
        own = self.store.add_member(self.group_id, "开发", "runner")
        other = self.store.add_member(self.group_id, "审查", "runner")
        self.store.append_message(self.group_id, "member", "开发", "自己的话", sender_id=own["id"])
        first = self.store.append_message(self.group_id, "user", "你", "已经完成的一次指令")
        late = self.store.append_message(self.group_id, "member", "审查", sender_id=other["id"], status="streaming")
        newer = self.store.append_message(self.group_id, "user", "你", "这次的指令")
        self.store.append_message(self.group_id, "member", "审查", sender_id=other["id"], status="failed")
        self.assertEqual(self.store.context_messages(self.group_id, own["id"], 0), [first, newer])
        watermark = self.store.context_watermark(self.group_id, own["id"], newer["id"])
        self.assertEqual(watermark, first["id"])
        late = self.store.update_message(late["id"], status="completed", content="后完成的回复")
        self.assertEqual(self.store.context_messages(self.group_id, own["id"], watermark), [late, newer])


    def test_legacy_db_can_recover_paused_runs_and_insert_new_records(self):
        legacy_schema = (
            SCHEMA.split("CREATE TABLE IF NOT EXISTS group_topics")[0].replace("    summary TEXT", "    max_hops INTEGER NOT NULL CHECK(max_hops BETWEEN 1 AND 10),\n    summary TEXT")
            .replace("    auto_returns INTEGER NOT NULL DEFAULT 0,\n", "")
            .replace("    lead_delivered_json TEXT NOT NULL DEFAULT '[]',\n", "")
            .replace("    return_results_json TEXT NOT NULL DEFAULT '[]',\n", "")
            .replace("    display_name TEXT NOT NULL COLLATE NOCASE,", "    alias TEXT NOT NULL COLLATE NOCASE,\n    display_name TEXT NOT NULL,")
            .replace("    UNIQUE(group_id, display_name)", "    UNIQUE(group_id, alias)")
            .replace("    pending_queue_json", """    hops_used INTEGER NOT NULL DEFAULT 0,
    max_hops INTEGER NOT NULL CHECK(max_hops > 0),
    recent_speakers_json TEXT NOT NULL DEFAULT '[]',
    pending_queue_json""")
            .replace("'active', 'paused_by_control'", "'active', 'paused_by_cap', 'paused_by_control', 'paused_by_quota'")
        )
        with tempfile.TemporaryDirectory() as directory:
            connection = sqlite3.connect(Path(directory) / "groups.db")
            with connection:
                connection.executescript(legacy_schema)
                connection.execute(
                    """INSERT INTO groups (id, name, workspace_id, max_hops, created_at_ms, updated_at_ms)
                       VALUES ('old', '旧群聊', 'workspace', 6, 1, 1)""",
                )
                connection.execute(
                    """INSERT INTO group_messages (id, group_id, sender_type, sender_name, content,
                                                   status, created_at_ms, updated_at_ms)
                       VALUES (1, 'old', 'user', '你', '旧消息', 'completed', 1, 1)""",
                )
                connection.executemany(
                    """INSERT INTO relay_runs (id, group_id, trigger_msg_id, mode, max_hops,
                                               status, created_at_ms, updated_at_ms)
                       VALUES (?, 'old', 1, 'targeted', 6, ?, 2, 2)""",
                    [("cap", "paused_by_cap"), ("quota", "paused_by_quota")],
                )
            connection.close()
            store = Store(directory)
            try:
                store.recover()
                self.assertEqual(store.get_group("old")["name"], "旧群聊")
                self.assertNotIn("max_hops", store.get_group("old"))
                self.assertEqual(store.get_message(1)["content"], "旧消息")
                self.assertEqual([run["status"] for run in store.list_runs("old")], ["stopped", "stopped"])
                old_run = store.get_run("cap")
                self.assertEqual((old_run["auto_returns"], old_run["lead_delivered"], old_run["return_results"]), (0, [], []))
                store.update_run("cap", lead_delivered=[1], return_results=[1])
                with closing(Store(directory)) as reopened:
                    old_run = reopened.get_run("cap")
                    self.assertEqual((old_run["lead_delivered"], old_run["return_results"]), ([1], [1]))
                group = store.create_group("新群聊", "workspace")
                legacy_member = store.add_member(group["id"], "规划者", "runner")
                self.assertEqual(legacy_member["display_name"], "规划者")
                self.assertNotIn("alias", legacy_member)
                message = store.append_message(group["id"], "user", "你", "新消息")
                run = store.create_run(group["id"], message["id"], "round_robin")
                self.assertEqual(run["status"], "active")
                self.assertNotIn("max_hops", run)
            finally:
                store.close()

    def test_member_changes_invalidate_the_affected_prompts(self):
        a = self.store.add_member(self.group_id, "成员 A", "runner", is_lead=True)
        b = self.store.add_member(self.group_id, "成员 B", "runner")

        def seed_both():
            for member in (a, b):
                self.store.update_member(member["id"], prompt_seeded=True, last_seen_msg_id=10)

        def seeds():
            members = self.store.list_members(self.group_id)[:2]
            self.assertEqual([member["last_seen_msg_id"] for member in members], [10, 10])
            return [bool(member["prompt_seeded"]) for member in members]

        seed_both()
        c = self.store.add_member(self.group_id, "成员 C", "runner")
        self.assertEqual(seeds(), [False, False])
        seed_both()
        self.store.remove_member(c["id"])
        self.assertEqual(seeds(), [False, False])
        for changes in ({"display_name": "新成员 B"}, {"is_lead": True}):
            seed_both()
            self.store.update_member(b["id"], **changes)
            self.assertEqual(seeds(), [False, False])
        for changes in ({"role_prompt": "负责验证"}, {"can_edit_files": False}):
            seed_both()
            self.store.update_member(b["id"], **changes)
            self.assertEqual(seeds(), [True, False])

    def test_old_database_adds_thinking_level_and_image_attachments_to_messages(self):
        member = self.store.add_member(self.group_id, "开发", "runner", thinking_level="medium")
        old = self.store.append_message(
            self.group_id, "member", "开发", "旧回复", sender_id=member["id"],
        )
        self.store.connection.execute("ALTER TABLE group_messages DROP COLUMN thinking_level")
        self.store.connection.execute("ALTER TABLE group_messages DROP COLUMN images_json")
        self.store.connection.execute("ALTER TABLE group_members DROP COLUMN identity_prompt_hash")
        reopened = Store(self.directory)
        self.addCleanup(reopened.close)
        history = reopened.get_message(old["id"])
        self.assertEqual((history["content"], history["thinking_level"], history["images"]), ("旧回复", None, []))
        reply = reopened.append_message(
            self.group_id, "member", "开发", "新回复", sender_id=member["id"], thinking_level="high",
        )
        self.assertEqual(reopened.get_message(reply["id"])["thinking_level"], "high")
        migrated = reopened.get_member(member["id"])
        self.assertEqual(migrated["thinking_level"], "medium")
        self.assertIsNone(migrated["identity_prompt_hash"])

    def test_attachment_remains_available_after_original_file_is_removed_and_store_reopens(self):
        original = Path(self.directory) / "original.png"
        original.write_bytes(base64.b64decode(PNG["data_base64"]))
        upload = {key: value for key, value in PNG.items() if key != "data_base64"}
        message = self.store.append_message(self.group_id, "user", "你", images=[{**upload, "path": str(original)}])
        original.unlink()
        reopened = Store(self.directory)
        self.addCleanup(reopened.close)
        saved, = reopened.get_message(message["id"])["images"]
        path = Path(saved["path"])
        self.assertEqual(saved, {**upload, "path": str(path)})
        self.assertEqual(path.parent, Path(self.directory).resolve() / "attachments")
        self.assertEqual(path.read_bytes(), base64.b64decode(PNG["data_base64"]))

    def test_legacy_database_adds_topics_and_migrates_concurrency_without_losing_history(self):
        member = self.store.add_member(self.group_id, "开发", "runner")
        template = self.store.create_member_template("开发模版", "runner", role_prompt="旧角色")
        self.store.update_member(member["id"], session_id="原会话")
        original = self.store.append_message(
            self.group_id, "member", "开发", "旧回复", sender_id=member["id"], session_id="原会话",
        )
        self.store.update_member(member["id"], last_seen_msg_id=original["id"],
                                 prompt_seeded=True, identity_prompt_hash="旧提示词")
        with self.store.connection:
            self.store.connection.execute("DROP TABLE member_instances")
            for table, column in (("groups", "topic_start_msg_id"), ("group_members", "max_concurrency"),
                                  ("group_messages", "instance_slot"), ("group_members", "service_tier"),
                                  ("member_templates", "service_tier")):
                self.store.connection.execute(f"ALTER TABLE {table} DROP COLUMN {column}")

        migrated = Store(self.directory)
        self.addCleanup(migrated.close)
        self.assertEqual(migrated.get_group(self.group_id)["topic_start_msg_id"], 0)
        self.assertEqual(migrated.get_member(member["id"])["max_concurrency"], 1)
        self.assertIsNone(migrated.get_member(member["id"])["service_tier"])
        self.assertEqual(migrated.get_member_template(template["id"]), template)
        migrated.update_member(member["id"], service_tier="priority")
        updated_template = migrated.update_member_template(template["id"], service_tier="priority")
        reopened = Store(self.directory)
        self.addCleanup(reopened.close)
        self.assertEqual(reopened.get_member(member["id"])["service_tier"], "priority")
        self.assertEqual(updated_template["service_tier"], "priority")
        self.assertEqual(reopened.get_member_template(template["id"]), updated_template)
        self.assertIsNone(migrated.get_message(original["id"])["instance_slot"])
        self.assertIsNone(migrated.update_member(member["id"], max_concurrency=3)["session_id"])
        slot1 = migrated.get_execution(member["id"], 1)
        self.assertEqual([slot1[field] for field in ("session_id", "last_seen_msg_id", "prompt_seeded",
                                                     "identity_prompt_hash")],
                         ["原会话", original["id"], 1, "旧提示词"])
        for slot in (2, 3):
            instance = migrated.get_or_create_instance(member["id"], slot)
            migrated.update_instance(instance["id"], session_id=f"会话{slot}")
        self.assertEqual(migrated.session_tags()["会话2"]["label"], "协作组 · 开发-2")
        self.assertEqual(migrated.group_session_ids(self.group_id), {"原会话", "会话2", "会话3"})
        migrated.update_member(member["id"], max_concurrency=2)
        self.assertIsNone(migrated.get_instance_by_session("会话3"))
        self.assertEqual(migrated.update_member(member["id"], max_concurrency=1)["session_id"], "原会话")
        self.assertEqual(migrated.list_member_instances(member_id=member["id"]), [])
        self.assertEqual(migrated.get_message(original["id"]), original)

    def test_instance_prompt_invalidation_and_cascade(self):
        member = self.store.add_member(self.group_id, "开发", "runner", max_concurrency=2)
        instance = self.store.get_or_create_instance(member["id"], 2)
        self.store.update_instance(instance["id"], session_id="实例会话", last_seen_msg_id=8)
        for change in ({"role_prompt": "开发"}, {"can_edit_files": False}, {"display_name": "实现"}):
            self.store.update_instance(instance["id"], prompt_seeded=True)
            self.store.update_member(member["id"], **change)
            self.assertEqual(self.store.get_execution(member["id"], 2)["prompt_seeded"], 0)
            self.assertEqual(self.store.get_execution(member["id"], 2)["session_id"], "实例会话")
        with self.assertRaisesRegex(ValueError, "冲突"):
            self.store.add_member(self.group_id, "实现-2", "runner")
        self.store.update_member(member["id"], model="新模型")
        self.assertIsNone(self.store.get_execution(member["id"], 2)["session_id"])
        self.store.remove_member(member["id"])
        self.assertEqual(self.store.list_member_instances(self.group_id), [])


class PromptTests(unittest.TestCase):
    def test_first_prompt_has_markdown_sections_then_verbatim_context(self):
        group = {"id": "grp-1", "name": "协作组", "description": "项目简介", "summary": "旧的交接",
                 "lead_member_id": "reviewer"}
        member = {
            "display_name": "审查", "role_prompt": "复核改动", "is_lead": True,
            "permission_mode": "read_only",
        }
        messages = [
            {"sender_name": "Bot", "content": "长消息\n" + "甲" * 6200 + "尾"},
            {"sender_name": "你", "content": "收到"},
        ]
        identity = build_identity_prompt(group, member, [member])
        self.assertEqual(
            identity,
            "[群聊：协作组 | `group_id=grp-1`] 你是「审查」。\n\n"
            "- **群简介**：项目简介\n"
            "- **角色**：复核改动\n"
            "- **限制**：本次只读，不修改工作区文件。\n"
            "- **交接摘要**：旧的交接\n\n"
            "#### 成员\n\n"
            "- **@审查**（Lead）\n\n"
            "#### 规则\n\n"
            "- 直接回复群聊；交接用 `@显示名[档位]`（对方仅见 `@对方` 之后内容）。\n"
            "- 非 Lead 成员完成自动接力任务后，若无需交接给特定成员，直接汇报即可。"
            "本轮分派的任务全部完成后，系统会自动汇回 Lead，无需各自提前点名 Lead。\n"
            "- 省略档位时使用成员的最大思考程度，指定档位时不可超过该上限。\n"
            "- 常规进度与结果直接在本轮回复中输出，不要调用 `post_group_message`；"
            '忙碌成员的追问默认排队，仅在需要向忙碌成员插话时调用 `post_group_message` 并传 `delivery_mode="steer"`，'
            "停止单个成员或槽位用 `stop_member`。\n"
            "- 所有群聊 MCP 工具（查群历史、`post_group_message`、`stop_member`、`request_user_decision` 等）"
            '仅使用本地 `tether` MCP（原生挂载的 `tether` 工具或 `mcp-cli -c "$TETHER_MCP_CONFIG"`），'
            "严禁通过 `codex_apps` 等云端桥接调用 Tether。\n"
            "- 用 `get_group` 查看成员及槽位的 `context_percent`。"
            "切换无关任务、上下文偏高或需干净重跑时，可用 `reset_member` 即时清空指定成员或槽位的上下文，仅 Lead 或 Bot 可调用，不改写话题交接摘要。\n"
            "- 遇到需要用户拍板的方案/权衡选择时，在群消息中说清背景与选项后，"
            "调用 `request_user_decision`（传入稳定的 `idempotency_key`）提交结构化选项，"
            "以便外部助手向用户弹出选择卡片；普通进度汇报和已拍板决策不要调用。",
        )
        incremental = f"[Bot] {messages[0]['content']}\n\n[你] 收到"
        self.assertEqual(build_prompt(messages, identity), f"{identity}\n\n---\n\n{incremental}")
        self.assertEqual(build_prompt(messages), incremental)
        self.assertEqual(build_prompt([], identity), identity)
        no_lead = build_identity_prompt({**group, "lead_member_id": None}, {**member, "is_lead": False}, [])
        self.assertNotIn("自动汇回 Lead", no_lead)
        self.assertIn("直接回复群聊", no_lead)
        quoted = build_prompt([
            {"sender_name": "执行者", "content": "打包完成", "quoted": True},
            {"sender_name": "你", "content": "@审查 帮我覆盖安装"},
        ])
        self.assertEqual(quoted, "[引用 执行者] 打包完成\n\n[你] @审查 帮我覆盖安装")
        summary = build_summary_prompt(group, messages)
        self.assertTrue(summary.endswith(f"#### 已有交接摘要\n\n旧的交接\n\n#### 消息历史\n\n{incremental}"))

    def test_identity_preserves_multiline_detail_blocks_inside_list_items(self):
        group = {
            "name": "协作组",
            "description": "\r\n项目背景\r\n当前目标\r\n  \r\n",
            "summary": "\n已完成首轮\n\n下一轮待验收\n",
        }
        member = {
            "display_name": "开发", "role_prompt": "\n先复核改动\n\n- 检查协议\n  - 核对字段\n- 运行测试\n",
            "is_lead": False, "permission_mode": None,
        }
        identity = build_identity_prompt(group, member, [member])
        self.assertEqual(
            identity.split("\n\n#### 成员")[0],
            "[群聊：协作组] 你是「开发」。\n\n"
            "- **群简介**：\n\n  项目背景\\\n  当前目标\n"
            "- **角色**：\n\n  先复核改动\n\n  - 检查协议\n    - 核对字段\n  - 运行测试\n"
            "- **交接摘要**：\n\n  已完成首轮\n\n  下一轮待验收",
        )

    def test_roster_lists_only_thinking_levels_at_or_below_maximum(self):
        group = {"name": "协作组", "description": " \r\n ", "summary": ""}
        base = {"runner_id": "runner", "is_lead": False, "role_prompt": "", "permission_mode": None}
        members = [
            {**base, "display_name": "开发", "model": "deep", "thinking_level": "medium", "max_concurrency": 5},
            {**base, "display_name": "验收", "model": "plain", "thinking_level": None},
        ]
        runner = {"model_thinking_levels": {"deep": ["high", "low", "medium"], "plain": []},
                  "default_thinking_level": "low"}
        identity = build_identity_prompt(group, members[0], members, {"runner": runner}, instance_slot=2)
        self.assertEqual(
            identity.split("\n\n#### 规则")[0],
            "[群聊：协作组] 你是「开发-2」（角色模板：开发）。\n\n"
            "#### 成员\n\n"
            "- **@开发**（最多 5 个任务，可用 `@开发-1`、`@开发-2` 分派；思考档位：`low/medium`，最大：`medium`）\n"
            "- **@验收**",
        )

class RelayHost:
    def __init__(self, store):
        self.store = store
        self.now = 0
        self.settings = DEFAULT_SETTINGS.copy()
        self.sessions = {}
        self.runners = {}
        self.bots = {}
        self.requests = []
        self.notices = []
        self.patches = []
        self.tags_updated = 0

    def clock(self):
        return self.now

    def rpc(self, method, params, callback=None):
        self.requests.append((method, params, callback))

    def take(self, method):
        index = next(i for i, request in enumerate(self.requests) if request[0] == method)
        _, params, callback = self.requests.pop(index)
        return params, callback

    def toast(self, message, tone="info"):
        self.notices.append(message)

    def group_changed(self, group_id):
        pass

    def redirect_hidden_message(self, group_id, topic_id, old_id, new_id):
        pass

    def message_changed(self, group_id, message_id):
        self.patches.append(message_id)

    def on_lead_message(self, group_id, topic_id, message, member):
        pass

    def sync_session_notifications(self):
        pass

    def generate_topic_title(self, group_id, topic_id, text):
        pass

    def session_tags_changed(self):
        pass

    def sync_session_tags(self):
        self.tags_updated += 1

    def track_session_unread(self, group_id, session_id, request_id, *, read_if_visible):
        pass

    def forget_session_unread(self, session_id):
        pass

    def clear_session_unread(self, group_id, session_id, **kwargs):
        pass


class OrchestrationTests(unittest.TestCase):
    def setUp(self):
        self.store = Store()
        self.addCleanup(self.store.close)
        self.host = RelayHost(self.store)
        self.relay = Orchestrator(self.host)
        self.host.orchestrator = self.relay
        self.group = self.store.create_group("研究组", "workspace")
        self.group_id = self.group["id"]

    def member(self, name, *, lead=False, session=True, runner_id="runner"):
        member = self.store.add_member(self.group_id, name, runner_id, is_lead=lead)
        if session:
            session_id = "session-" + name
            self.host.sessions[session_id] = {"id": session_id, "status": "idle", "model": "model"}
            member = self.store.update_member(member["id"], session_id=session_id)
        return member

    def event(self, session_id, request_id, event_type, **data):
        self.relay.handle_event("core.session_event", {"event": {
            "session_id": session_id, "request_id": request_id, "kind": {"type": event_type, **data},
        }})

    def accept(self, member, slot=None):
        params, callback = self.host.take("core.send_prompt")
        session_id = self.store.get_execution(member["id"], slot)["session_id"]
        self.assertEqual(params["session_id"], session_id)
        request_id = "request-" + params["sender"].rsplit(":", 1)[-1]
        callback(True, {"request_id": request_id}, None)
        return params

    def finish(self, member, content, slot=None):
        turn = next(turn for turn in self.relay.turns.values()
                    if turn.member_id == member["id"] and turn.instance_slot == slot)
        self.event(turn.session_id, turn.request_id, "assistant_delta", text=content)
        self.event(turn.session_id, turn.request_id, "completed", summary="完成")
        return self.store.get_message(turn.message_id)

    def test_session_binding_cache_tracks_instances_and_ignores_ordinary_deltas(self):
        member = self.member("开发")
        member_id, sid = member["id"], member["session_id"]
        self.assertEqual(self.store.session_bindings.get(sid), (self.group["topic_id"], member_id, None))
        self.store.update_member(member_id, max_concurrency=2)
        self.assertEqual(self.store.session_bindings.get(sid), (self.group["topic_id"], member_id, 1))
        instance = self.store.get_or_create_instance(member_id, 2)
        self.store.update_instance(instance["id"], session_id="second")
        self.assertEqual(self.store.session_bindings.get("second"), (self.group["topic_id"], member_id, 2))
        self.store.update_instance(instance["id"], session_id="rebound")
        self.assertNotIn("second", self.store.session_bindings)
        self.assertEqual(self.store.session_bindings["rebound"], (self.group["topic_id"], member_id, 2))
        self.store.update_member(member_id, max_concurrency=1)
        self.assertNotIn("rebound", self.store.session_bindings)
        self.assertEqual(self.store.session_bindings.get(sid), (self.group["topic_id"], member_id, None))
        self.store.remove_member(member_id)
        queries = []
        self.store.connection.set_trace_callback(queries.append)
        for session_id in (sid, "second", "ordinary"):
            self.event(session_id, "request", "assistant_delta", text="普通会话")
        self.assertEqual(queries, [])

    def test_mentions_ignore_code_and_identifier_substrings(self):
        names = ["Lead", "Lead_2", "审查", "foo-bar", "agy 规划者"]
        content = "\n".join([
            "local@Lead @lead_2 @审查 @LEAD_2 @lead_more @foo-bar @foo-bar-longer @agy 规划者",
            "`@Lead` `` @Lead `` `跨行",
            "@Lead` @ALL",
            "```python",
            "@Lead",
            "```",
            "@Lead.",
        ])
        self.assertEqual(parse_mentions(content, names), ["Lead_2", "审查", "foo-bar", "agy 规划者", "all", "Lead"])
        self.assertEqual(
            parse_mentions("@all @lEAD; @审查", names, "member"), ["Lead", "审查"],
        )

    def test_thinking_markers_match_whole_names_case_insensitively_and_ignore_code(self):
        names = ["规划者", "Codex 执行者", "审查"]
        content = (
            'local@规划者[low] @CODEX 执行者【XHigh】 @审查[ MEDIUM ] `@规划者[low]`\n'
            '```python\n@规划者[high]\n```\n~~~text\n@规划者[xhigh]\n~~~\n\n'
            '    @规划者[medium]\n\n@ALL[HiGh] @Codex 执行者'
        )
        self.assertEqual(
            parse_mention_levels(content, names, "bot"),
            {"Codex 执行者": "xhigh", "审查": "medium", "all": "high"},
        )
        self.assertEqual(parse_mention_levels(content, names, "member"),
                         {"Codex 执行者": "xhigh", "审查": "medium"})

    def test_broadcast_and_planner_clamp_to_per_model_maximums(self):
        self.host.runners["runner"] = {
            "default_model": "deep", "default_thinking_level": "medium",
            "model_thinking_levels": {"deep": ["xhigh", "medium", "high"], "plain": []},
        }
        lead = self.member("规划者", session=False, lead=True)
        self.store.update_member(lead["id"], model="deep", thinking_level="medium")
        worker = self.member("Codex 执行者")
        self.store.update_member(worker["id"], model="deep", thinking_level="medium")
        self.store.update_member(worker["id"], session_id=worker["session_id"])
        self.host.sessions[worker["session_id"]]["model"] = "deep"
        review = self.member("验证")
        self.store.update_member(review["id"], model="deep")
        self.store.update_member(review["id"], session_id=review["session_id"])
        self.host.sessions[review["session_id"]].update(model="deep", thinking_level="medium")
        plain = self.member("记录")
        self.store.update_member(plain["id"], model="plain")
        self.store.update_member(plain["id"], session_id=plain["session_id"])
        self.host.sessions[plain["session_id"]]["model"] = "plain"

        post = self.relay.post_message(self.group_id, "@ALL【HIGH】 @验证[impossible] 检查改动", sender_type="bot")
        run_id = post["relay_run_id"]
        pending = {entry["member_id"]: entry["thinking_level"]
                   for entry in self.store.get_run(run_id)["pending_queue"]}
        self.assertEqual(pending, {worker["id"]: "medium", review["id"]: None, plain["id"]: None})
        params, created = self.host.take("core.create_session")
        self.assertIs(params["managed"], True)
        self.assertEqual((params["title"], params["thinking_level"]), ("检查改动", "medium"))
        created(True, {"id": "planner", "model": "deep", "thinking_level": "medium"}, None)
        dispatched = self.accept(lead)
        self.assertEqual(dispatched["thinking_level"], "medium")
        self.assertIn("- **@Codex 执行者**（思考档位：`medium`，最大：`medium`）", dispatched["prompt"])
        planner_reply = self.finish(lead, "请 @codex 执行者[XHIGH] 接手")
        self.assertEqual(planner_reply["thinking_level"], "medium")

        update, updated = self.host.take("core.update_session")
        self.assertEqual(update, {"session_id": worker["session_id"], "thinking_level": "medium"})
        updated(True, {"id": worker["session_id"], "thinking_level": "medium"}, None)
        self.assertEqual(self.accept(worker)["thinking_level"], "medium")
        self.assertEqual(self.finish(worker, "已完成")["thinking_level"], "medium")
        self.assertEqual(self.store.get_member(worker["id"])["thinking_level"], "medium")
        self.assertEqual(self.host.sessions[worker["session_id"]]["thinking_level"], "medium")
        self.assertEqual(self.accept(review)["thinking_level"], "medium")
        self.assertEqual(self.finish(review, "验证完成")["thinking_level"], "medium")
        self.assertNotIn("thinking_level", self.accept(plain))
        self.assertIsNone(self.finish(plain, "已记录")["thinking_level"])
        prompt = self.accept(lead)["prompt"]
        self.assertIn("[接力汇回]", prompt)
        self.assertIn("[Codex 执行者] 已完成", prompt)
        self.finish(lead, "汇总完成")
        self.assertEqual(self.store.get_run(run_id)["status"], "completed")

    def test_round_robin_delegation_survives_direct_replies_until_next_delegation(self):
        lead, worker = self.member("规划者"), self.member("开发", lead=True, runner_id="executor")
        self.host.runners["executor"] = {"thinking_levels": ["high", "medium", "low"]}
        self.host.sessions[worker["session_id"]]["thinking_level"] = "high"

        def accept_worker(level):
            session_id = worker["session_id"]
            if self.host.sessions[session_id]["thinking_level"] != level:
                params, updated = self.host.take("core.update_session")
                self.assertEqual(params, {"session_id": session_id, "thinking_level": level})
                updated(True, {"id": session_id, "thinking_level": level}, None)
            self.accept(worker)
            reply = self.finish(worker, "已处理")
            self.assertEqual(reply["thinking_level"], level)
            return reply

        self.relay.post_message(self.group_id, "@all[low] 开始")
        self.accept(lead)
        self.finish(lead, "@开发[low] 处理")
        self.assertIsNone(self.store.get_member(worker["id"])["delegated_thinking_level"])
        reply = accept_worker("low")
        self.assertEqual(self.store.get_member(worker["id"])["delegated_thinking_level"], "low")

        for content, reference, expected in (
            ("@开发[ultra] 复核", None, "high"),
            ("继续细化", reply["id"], "low"),
            ("@开发[impossible] 继续", None, "low"),
            ("Lead 请总结", None, "low"),
        ):
            self.relay.post_message(self.group_id, content, reply_to_msg_id=reference)
            accept_worker(expected)
            self.assertEqual(self.store.get_member(worker["id"])["delegated_thinking_level"], "low")

        for marker, expected, remembered in (("[medium]", "medium", "medium"), ("", "high", None)):
            self.relay.post_message(self.group_id, "@规划者 重新分派")
            self.accept(lead)
            self.finish(lead, f"@开发{marker} 处理")
            accept_worker(expected)
            self.assertEqual(self.store.get_member(worker["id"])["delegated_thinking_level"], remembered)

    def test_round_robin_latest_bare_delegation_clears_the_earlier_override(self):
        first, second = self.member("规划"), self.member("审查")
        worker = self.member("执行", runner_id="executor")
        self.host.runners["executor"] = {"thinking_levels": ["medium", "high", "low"]}
        self.host.sessions[worker["session_id"]]["thinking_level"] = "high"
        self.store.update_member(worker["id"], thinking_level="high", delegated_thinking_level="low")

        message = self.relay.post_message(self.group_id, "@all 依次发言")
        self.accept(first)
        self.finish(first, "@执行[medium] 先查")
        pending = self.store.get_run(message["relay_run_id"])["pending_queue"]
        self.assertEqual([(entry["member_id"], entry["thinking_level"]) for entry in pending],
                         [(worker["id"], "medium")])
        self.accept(second)
        self.finish(second, "@执行 重新检查")
        self.assertEqual(self.accept(worker)["thinking_level"], "high")
        self.assertEqual(self.finish(worker, "检查完成")["thinking_level"], "high")
        self.assertIsNone(self.store.get_member(worker["id"])["delegated_thinking_level"])

    def test_casefold_clamps_mixed_catalog_and_uses_safe_fallback_for_removed_maximum(self):
        runner = {"thinking_levels": ["XHIGH", "high", "MEDIUM"], "default_thinking_level": "XHIGH"}
        self.host.runners["runner"] = runner
        worker = self.member("执行")
        self.store.update_member(worker["id"], thinking_level="HIGH")
        self.host.sessions[worker["session_id"]]["thinking_level"] = "high"
        self.assertEqual(ui.member_thinking_levels(runner, "model"), ("MEDIUM", "high", "XHIGH"))
        self.relay.post_message(self.group_id, "@执行[xhigh] 检查")
        self.assertEqual(self.accept(worker)["thinking_level"], "high")
        self.finish(worker, "检查完成")

        runner["thinking_levels"] = ["XHIGH", "MEDIUM", "Low"]
        self.relay.post_message(self.group_id, "@执行 继续")
        params, updated = self.host.take("core.update_session")
        self.assertEqual(params["thinking_level"], "MEDIUM")
        updated(True, params, None)
        self.assertEqual(self.accept(worker)["thinking_level"], "MEDIUM")
        self.assertEqual(self.finish(worker, "复核完成")["thinking_level"], "MEDIUM")

        self.assertEqual(ui.member_max_thinking_level(runner, "model", "minimal"), "XHIGH")
        runner.pop("default_thinking_level")
        self.assertEqual(ui.member_max_thinking_level(runner, "model", "minimal"), "Low")
        self.assertEqual(ui.member_max_thinking_level(runner, "model", None), "XHIGH")

    def test_delegated_thinking_isolated_per_slot_and_cleared_on_session_deletion(self):
        planner = self.member("规划者")
        worker = self.store.add_member(self.group_id, "开发", "executor", thinking_level="high", max_concurrency=2)
        self.host.runners["executor"] = {"thinking_levels": ["high", "low", "medium"]}
        for slot in (1, 2):
            instance = self.store.get_or_create_instance(worker["id"], slot)
            session_id = f"槽位{slot}"
            self.store.update_instance(instance["id"], session_id=session_id)
            self.host.sessions[session_id] = {"id": session_id, "status": "idle", "thinking_level": "high"}

        self.relay.post_message(self.group_id, "@规划者 请分派")
        self.accept(planner)
        self.finish(planner, "@开发-2[low] 检查")
        update, updated = self.host.take("core.update_session")
        self.assertEqual(update, {"session_id": "槽位2", "thinking_level": "low"})
        updated(True, {"id": "槽位2", "thinking_level": "low"}, None)
        self.accept(worker, 2)
        reply = self.finish(worker, "发现问题", 2)

        for slot, content, reference, level in (
            (1, "@开发-1 核对", None, "high"),
            (2, "@开发-2 继续", None, "low"),
            (2, "请细化", reply["id"], "low"),
        ):
            self.relay.post_message(self.group_id, content, reply_to_msg_id=reference)
            self.accept(worker, slot)
            self.assertEqual(self.finish(worker, "已完成", slot)["thinking_level"], level)
        self.assertIsNone(self.store.get_execution(worker["id"], 1)["delegated_thinking_level"])
        self.assertEqual(self.store.get_execution(worker["id"], 2)["delegated_thinking_level"], "low")
        self.relay.handle_event("core.session_deleted", {"session_id": "槽位2"})
        slot = self.store.get_execution(worker["id"], 2)
        self.assertEqual((slot["session_id"], slot["delegated_thinking_level"]), (None, None))

    def test_thinking_level_syncs_across_overrides_reverts_and_queued_turns(self):
        self.host.runners["runner"] = {
            "default_model": "deep", "default_thinking_level": "xhigh",
            "model_thinking_levels": {"deep": ["low", "medium", "high", "xhigh"]},
        }
        worker = self.member("执行者")
        self.store.update_member(worker["id"], model="deep", thinking_level="xhigh")
        self.store.update_member(worker["id"], session_id=worker["session_id"])
        sid = worker["session_id"]
        self.host.sessions[sid].update(model="deep", thinking_level="xhigh", status="idle")

        # 1. 规划者以 [medium] 发起时，空闲会话先同步为 medium 再发送
        self.relay.post_message(self.group_id, "@执行者[medium] 精准收口")
        update, updated = self.host.take("core.update_session")
        self.assertEqual(update, {"session_id": sid, "thinking_level": "medium"})
        updated(True, {"id": sid, "thinking_level": "medium"}, None)
        self.assertEqual(self.accept(worker)["thinking_level"], "medium")
        self.finish(worker, "收口完成")
        self.assertEqual(self.host.sessions[sid]["thinking_level"], "medium")
        self.assertEqual(self.store.get_member(worker["id"])["thinking_level"], "xhigh")

        # 2. 后续裸 @执行者（未带档位）时，自动恢复成员模板默认档位 xhigh
        self.relay.post_message(self.group_id, "@执行者 继续常规任务")
        revert, reverted = self.host.take("core.update_session")
        self.assertEqual(revert, {"session_id": sid, "thinking_level": "xhigh"})
        reverted(True, {"id": sid, "thinking_level": "xhigh"}, None)
        self.assertEqual(self.accept(worker)["thinking_level"], "xhigh")
        self.finish(worker, "常规完成")
        self.assertEqual(self.host.sessions[sid]["thinking_level"], "xhigh")

        # 3. 会话运行中收到带 [low] 的排队任务时，等会话空闲后再同步会话档位为 low
        self.host.sessions[sid]["status"] = "running"
        self.relay.handle_event("core.session_updated", {"session": self.host.sessions[sid]})
        self.relay.post_message(self.group_id, "@执行者[low] 顺手跑单测")
        queued, queued_cb = self.host.take("core.submit_follow_up")
        self.assertEqual(queued["thinking_level"], "low")
        queued_cb(True, {"outcome": "queued", "queued_id": "q-low"}, None)
        self.event(sid, "q-low", "prompt", sender=queued["sender"])
        self.event(sid, "q-low", "assistant_delta", text="全绿")
        self.event(sid, "q-low", "completed")
        self.assertEqual([req[0] for req in self.host.requests], [])
        self.host.sessions[sid]["status"] = "completed"
        self.relay.handle_event("core.session_updated", {"session": self.host.sessions[sid]})
        post_sync, post_cb = self.host.take("core.update_session")
        self.assertEqual(post_sync, {"session_id": sid, "thinking_level": "low"})
        post_cb(True, {"id": sid, "thinking_level": "low"}, None)
        self.assertEqual(self.host.sessions[sid]["thinking_level"], "low")

    def test_next_turn_replaces_queue_writeback_and_submits_its_maximum_explicitly(self):
        self.host.runners["runner"] = {"thinking_levels": ["medium", "high"]}
        worker = self.member("开发")
        sid = worker["session_id"]
        session = self.host.sessions[sid]
        session.update(status="running", thinking_level="high")
        self.relay.post_message(self.group_id, "@开发[medium] 当前工作之后检查")
        queued, accepted = self.host.take("core.submit_follow_up")
        self.assertEqual(queued["thinking_level"], "medium")
        accepted(True, {"outcome": "queued", "queued_id": "q-medium"}, None)
        self.event(sid, "q-medium", "prompt", sender=queued["sender"])
        self.relay.post_message(self.group_id, "@开发 然后复核", delivery_mode="queue")
        follow_up, accepted = self.host.take("core.submit_follow_up")
        self.assertEqual((follow_up["mode"], follow_up["thinking_level"]), ("queue", "high"))
        accepted(True, {"outcome": "queued", "queued_id": "q-high"}, None)

        session["status"] = "idle"
        self.event(sid, "q-medium", "completed")
        self.assertEqual(self.host.requests, [])
        self.event(sid, "q-high", "prompt", sender=follow_up["sender"])
        self.assertEqual(self.finish(worker, "复核完成")["thinking_level"], "high")
        self.relay.handle_event("core.session_updated", {"session": session})
        self.assertEqual(self.host.requests, [])

        session["status"] = "running"
        self.relay.post_message(self.group_id, "@开发 外部轮次之后继续", delivery_mode="queue")
        queued, _ = self.host.take("core.submit_follow_up")
        self.assertEqual(queued["thinking_level"], "high")

    def test_cancel_unstarted_host_queue_turn_never_writes_back_its_options(self):
        self.host.runners["runner"] = {"thinking_levels": ["medium", "high"]}
        worker = self.member("开发")
        sid = worker["session_id"]
        session = self.host.sessions[sid]
        session.update(status="running", thinking_level="high")
        self.relay.post_message(self.group_id, "@开发[medium] 稍后检查")
        _, accepted = self.host.take("core.submit_follow_up")
        accepted(True, {"outcome": "queued", "queued_id": "q-medium"}, None)
        message_id = self.relay.turns[(self.group["topic_id"], worker["id"])].message_id
        entry, = self.relay.queued_for_member(self.group_id, worker["id"])
        self.assertTrue(self.relay.cancel_queued(self.group_id, entry["queued_id"]))
        params, removed = self.host.take("core.remove_queued")
        self.assertEqual(params, {"session_id": sid, "queued_id": "q-medium"})
        removed(True, {"removed": True}, None)

        session["status"] = "idle"
        self.relay.handle_event("core.session_updated", {"session": session})
        self.assertEqual(self.host.requests, [])
        self.assertEqual(self.store.get_message(message_id)["status"], "cancelled")
        self.assertEqual(session["thinking_level"], "high")

    def test_member_service_tier_is_used_for_creation_and_existing_session_dispatch(self):
        self.host.runners["runner"] = {
            "model_service_tiers": {"model": SPEED_TIERS},
            "model_default_service_tiers": {"model": "default"},
        }
        worker = self.member("执行者", session=False)
        self.store.update_member(worker["id"], model="model", thinking_level="high", service_tier="priority")
        self.relay.post_message(self.group_id, "@执行者 开始")
        create, created = self.host.take("core.create_session")
        self.assertEqual(create["service_tier"], "priority")
        sid = "original"
        created(True, {"id": sid, "model": "model", "service_tier": "priority", "status": "idle"}, None)
        self.assertNotIn("service_tier", self.accept(worker))
        self.finish(worker, "已开始")

        self.host.sessions[sid]["service_tier"] = "default"
        self.relay.post_message(self.group_id, "@执行者 继续")
        update, updated = self.host.take("core.update_session")
        self.assertEqual(update, {"session_id": sid, "service_tier": "priority"})
        self.assertEqual(self.host.requests, [])
        updated(True, {"id": sid, "service_tier": "priority"}, None)
        self.assertNotIn("service_tier", self.accept(worker))
        self.finish(worker, "已继续")

        self.store.update_member(worker["id"], service_tier=None)
        self.host.sessions[sid]["status"] = "running"
        self.relay.handle_event("core.session_updated", {"session": self.host.sessions[sid]})
        self.relay.post_message(self.group_id, "@执行者 按默认速度执行", delivery_mode="queue")
        queued, accepted = self.host.take("core.submit_follow_up")
        self.assertEqual((queued["session_id"], queued["service_tier"], queued["mode"]), (sid, "default", "queue"))
        accepted(True, {"outcome": "queued", "queued_id": "q-speed"}, None)
        self.event(sid, "q-speed", "prompt", sender=queued["sender"])
        self.event(sid, "q-speed", "completed")
        self.host.sessions[sid]["status"] = "completed"
        self.relay.handle_event("core.session_updated", {"session": self.host.sessions[sid]})
        clear, cleared = self.host.take("core.update_session")
        self.assertEqual(clear, {"session_id": sid, "service_tier": None})
        cleared(True, {"id": sid, "service_tier": None}, None)
        self.assertIsNone(self.host.sessions[sid]["service_tier"])
        self.assertEqual(self.store.get_member(worker["id"])["session_id"], sid)

    def test_reply_records_default_resolved_after_turn_start(self):
        worker = self.member("开发")
        self.relay.post_message(self.group_id, "@开发 开始")
        self.assertNotIn("thinking_level", self.accept(worker))
        turn = self.relay.turns[(self.group["topic_id"], worker["id"])]
        self.assertIsNone(self.store.get_message(turn.message_id)["thinking_level"])
        self.host.sessions[worker["session_id"]]["thinking_level"] = "high"
        self.assertEqual(self.finish(worker, "已完成")["thinking_level"], "high")

    def test_targeted_fanout_lead_and_reply(self):
        lead = self.member("Lead", lead=True)
        other = self.member("review")
        direct = self.relay.post_message(self.group_id, "开始")
        self.assertEqual({turn.member_id for turn in self.relay.turns.values()}, {lead["id"]})
        self.accept(lead)
        original = self.finish(lead, "请查看")
        self.assertEqual(self.store.get_run(direct["relay_run_id"])["status"], "completed")
        self.relay.post_message(self.group_id, "这里有答复", reply_to_msg_id=original["id"])
        self.assertEqual({turn.member_id for turn in self.relay.turns.values()}, {lead["id"]})
        self.accept(lead)
        self.finish(lead, "收到")
        multi = self.relay.post_message(self.group_id, "@review @LEAD", reply_to_msg_id=original["id"])
        self.assertEqual({turn.member_id for turn in self.relay.turns.values()}, {lead["id"], other["id"]})
        self.accept(other)
        self.accept(lead)
        self.assertEqual(self.store.get_run(multi["relay_run_id"])["mode"], "targeted")

    def test_targeted_handoff_keeps_received_images_through_queue_and_text_only_runner(self):
        self.host.runners = {"vision": {"supports_images": True}, "text": {"supports_images": False}}
        lead = self.member("lead", lead=True, runner_id="vision")
        planner = self.member("plan", runner_id="text")
        worker = self.member("work", runner_id="vision")
        self.store.append_message(self.group_id, "user", "你", images=[{**PNG, "filename": "无关.png"}])
        self.host.sessions[lead["session_id"]]["status"] = "running"
        message = self.relay.post_message(self.group_id, "", images=[PNG], delivery_mode="queue")
        image, = message["images"]
        queued, callback = self.host.take("core.submit_follow_up")
        attachment = {"path": image["path"], "name": "截图.png", "mime_type": "image/png"}
        self.assertEqual(queued["images"], [attachment])
        self.assertEqual(queued["mode"], "queue")
        callback(True, {"outcome": "queued", "queued_id": "queued"}, None)
        self.event(lead["session_id"], "actual-request", "prompt", sender=queued["sender"])
        self.finish(lead, "前置分析不随接力发送。\n\n@plan 核对截图")
        first_handoff = self.accept(planner)
        self.assertNotIn("images", first_handoff)
        self.assertIn("[图片: 截图.png] " + image["path"], first_handoff["prompt"])
        self.assertNotIn("前置分析", first_handoff["prompt"])
        self.assertNotIn("无关.png", first_handoff["prompt"])
        self.finish(planner, "@work 继续核对")
        self.assertEqual(self.accept(worker)["images"], [attachment])

    def test_round_robin_passes_images_from_unread_messages_and_quotes_once(self):
        self.host.runners = {"runner": {"supports_images": True}}
        first, second = self.member("first"), self.member("second")
        old = self.store.append_message(self.group_id, "user", "你", images=[PNG])
        self.relay.post_message(
            self.group_id, "@all 核对两张图", reply_to_msg_id=old["id"], images=[{**PNG, "filename": "新图.png"}],
        )
        prompt = self.accept(first)
        paths = [image["path"] for image in prompt["images"]]
        self.assertEqual(len(paths), 2)
        self.assertEqual(paths[0], old["images"][0]["path"])
        self.finish(first, "@second 继续")
        prompt = self.accept(second)
        self.assertEqual([image["path"] for image in prompt["images"]], paths)
        self.assertIn("@second 继续", prompt["prompt"])

    def test_no_lead_and_passive_runner_do_not_dispatch(self):
        member = self.member("review")
        post = self.relay.post_message(self.group_id, "请检查")
        self.assertEqual(self.store.get_run(post["relay_run_id"])["status"], "completed")
        self.assertIn("请 @成员", self.host.notices[0])
        self.relay.post_message(self.group_id, "@all @review", sender_type="member", sender_id="external-runner")
        self.assertNotIn((self.group["topic_id"], member["id"]), self.relay.turns)
        code_example = self.relay.post_message(self.group_id, "    @review[high]")
        self.assertEqual(code_example["mentions"], [])
        self.assertNotIn((self.group["topic_id"], member["id"]), self.relay.turns)

    def test_round_robin_waits_for_completed_public_context(self):
        first = self.member("first", session=False)
        second = self.member("second")
        human = self.relay.post_message(self.group_id, "@ALL 汇报一下")
        self.assertEqual({turn.member_id for turn in self.relay.turns.values()}, {first["id"]})
        create, callback = self.host.take("core.create_session")
        self.assertEqual(create["title"], "汇报一下")
        callback(True, {"id": "first-session"}, None)
        self.assertEqual(self.host.tags_updated, 1)
        self.accept(first)
        message = self.finish(first, "第一位刚得到的结论 @second")
        self.assertIn(message["id"], self.host.patches)
        self.assertEqual({turn.member_id for turn in self.relay.turns.values()}, {second["id"]})
        prompt = self.accept(second)["prompt"]
        self.assertIn("第一位刚得到的结论", prompt)
        self.finish(second, "@ALL @second 正常结束")
        self.assertEqual(self.store.get_run(human["relay_run_id"])["status"], "completed")

    def test_repeated_handoffs_continue_until_manual_stop(self):
        a, b = self.member("a"), self.member("b")
        message = self.relay.post_message(self.group_id, "@a 开始")
        run_id = message["relay_run_id"]
        for index in range(12):
            member, target = (a, b) if index % 2 == 0 else (b, a)
            self.accept(member)
            self.finish(member, f"请 @{target['display_name']} 接手")
            self.assertEqual(self.store.get_run(run_id)["status"], "active")
        self.assertEqual(self.relay.stop(self.group_id), 1)
        self.assertEqual(self.store.get_run(run_id)["status"], "stopped")
        self.assertEqual(self.store.get_run(run_id)["pending_queue"], [])
        self.assertFalse(any(message["sender_type"] == "system"
                             for message in self.store.list_messages(self.group_id)))

    def test_roster_change_during_seed_dispatch_is_retried_on_next_turn(self):
        a = self.member("a")
        self.relay.post_message(self.group_id, "@a 开始")
        self.member("b")
        self.assertNotIn("@b", self.accept(a)["prompt"])
        self.assertFalse(self.store.get_member(a["id"])["prompt_seeded"])
        self.finish(a, "收到")
        self.relay.post_message(self.group_id, "@a 再看")
        prompt = self.accept(a)["prompt"]
        self.assertIn("#### 成员\n\n- **@a**\n- **@b**", prompt)
        self.finish(a, "说明完毕")
        self.relay.post_message(self.group_id, "@a 继续")
        self.assertEqual(self.accept(a)["prompt"], "[你] @a 继续")

    def test_existing_seeded_session_refreshes_identity_once_per_catalog_change(self):
        planner, worker = self.member("规划者"), self.member("开发", runner_id="executor")
        self.store.update_member(planner["id"], prompt_seeded=True)
        self.host.runners["executor"] = {"thinking_levels": ["low", "medium"], "default_thinking_level": "medium"}
        for level in ("medium", "high"):
            with self.subTest(level=level):
                self.host.runners["executor"]["thinking_levels"] = ["low", level]
                self.host.runners["executor"]["default_thinking_level"] = level
                self.relay.post_message(self.group_id, "@规划者 开始")
                prompt = self.accept(planner)["prompt"]
                self.assertIn(f"- **@开发**（思考档位：`low/{level}`，最大：`{level}`）", prompt)
                self.assertIn("@显示名[档位]", prompt)
                self.finish(planner, "收到")
                self.relay.post_message(self.group_id, "@规划者 继续")
                self.assertEqual(self.accept(planner)["prompt"], "[你] @规划者 继续")
                self.finish(planner, "继续完成")
        self.assertEqual(self.store.get_member(planner["id"])["session_id"], planner["session_id"])

    def test_control_pauses_and_resumes_serial_routing(self):
        a, b = self.member("a"), self.member("b")
        post = self.relay.post_message(self.group_id, "@all 汇报")
        self.accept(a)
        session_id = a["session_id"]
        approval = {"approval_id": "approve", "title": "确认", "options": [],
                    "request_id": self.relay.turns[(self.group["topic_id"], a["id"])].request_id}
        self.relay.handle_event("core.approval_updated", {"session_id": session_id, "approval": approval})
        self.assertEqual(self.store.get_run(post["relay_run_id"])["status"], "paused_by_control")
        self.assertEqual(self.relay.controls_for_group(self.group_id)[0]["member"]["id"], a["id"])
        self.assertEqual(self.relay.member_state(a)["status"], "waiting")
        self.relay.respond_approval(session_id, "approve", "allow")
        request, callback = self.host.take("core.respond_approval")
        self.assertEqual(request["option_id"], "allow")
        callback(True, {}, None)
        self.assertNotIn((self.group["topic_id"], b["id"]), self.relay.turns)
        self.relay.handle_event("core.approval_updated", {"session_id": session_id, "approval": None})
        question = {"question_id": "question", "questions": [{"id": "choice"}],
                    "request_id": self.relay.turns[(self.group["topic_id"], a["id"])].request_id}
        self.relay.handle_event("core.question_updated", {"session_id": session_id, "question": question})
        self.relay.answer_question(session_id, "question", [{"id": "choice", "selected": ["yes"]}])
        request, callback = self.host.take("core.answer_question")
        self.assertEqual(request["answers"][0]["selected"], ["yes"])
        callback(True, {}, None)
        self.relay.handle_event("core.question_updated", {"session_id": session_id, "question": None})
        self.finish(a, "收到审批后已完成")
        self.accept(b)

    def test_busy_queue_tracks_early_prompt_and_omits_private_data(self):
        member = self.member("one")
        self.host.runners["runner"] = {"thinking_levels": ["high"]}
        post = self.relay.post_message(self.group_id, "@one[high] 工作", delivery_mode="queue")
        update, updated = self.host.take("core.update_session")
        self.assertEqual(update, {"session_id": member["session_id"], "thinking_level": "high"})
        updated(False, None, {"code": "busy"})
        original, callback = self.host.take("core.send_prompt")
        self.assertEqual(original["thinking_level"], "high")
        callback(False, None, {"code": "busy"})
        params, callback = self.host.take("core.submit_follow_up")
        self.assertEqual(params["mode"], "queue")
        self.assertEqual(params["thinking_level"], "high")
        session = member["session_id"]
        self.event(session, "queued-id", "prompt", sender=params["sender"], text="内部指令")
        self.event(session, "queued-id", "thought_delta", text="不能存储的思考")
        self.event(session, "queued-id", "tool_call", tool_name="shell", summary="不能存储的工具输出")
        record = self.store.list_messages(self.group_id)[-1]
        self.assertEqual(record["tool_hint"], "shell")
        self.event(session, "queued-id", "assistant_delta", text="公共结论")
        self.event(session, "queued-id", "completed", summary="不能替换公共结论")
        callback(True, {"outcome": "queued", "queued_id": "queued-id"}, None)
        record = self.store.get_message(record["id"])
        self.assertEqual((record["status"], record["content"], record["request_id"]), ("completed", "公共结论", "queued-id"))
        self.assertEqual(self.store.get_run(post["relay_run_id"])["status"], "completed")

    def test_host_queue_start_failure_releases_next_member(self):
        a, b = self.member("a"), self.member("b")
        session_id = a["session_id"]
        self.host.sessions[session_id]["status"] = "running"
        self.relay.post_message(self.group_id, "@all 汇报")
        _, queued = self.host.take("core.submit_follow_up")
        queued(True, {"outcome": "queued", "queued_id": "queued-id"}, None)
        message_id = self.relay.turns[(self.group["topic_id"], a["id"])].message_id
        self.event(session_id, "prior-request", "completed", summary="上一轮完成")
        self.assertEqual(self.host.requests, [])

        self.relay.handle_event("core.queue_start_failed", {
            "session_id": session_id,
            "message": "工作区已经移动",
        })
        params, removed = self.host.take("core.remove_queued")
        self.assertEqual(params, {"session_id": session_id, "queued_id": "queued-id"})
        removed(True, {"removed": True}, None)
        self.assertEqual(self.store.get_message(message_id)["status"], "failed")
        self.assertEqual(self.store.get_message(message_id)["tool_hint"], "工作区已经移动")
        self.accept(b)

    def test_busy_session_clears_permission_before_sending_instead_of_using_host_queue(self):
        member = self.member("开发")
        session_id = member["session_id"]
        session = self.host.sessions[session_id]
        session.update(status="running", permission_mode="full_access")
        self.relay.post_message(self.group_id, "@开发 继续当前工作")
        self.assertEqual(self.host.requests, [])
        self.assertEqual(self.relay._pending_option_sync[session_id], {"permission_mode": None})
        turn = self.relay.turns[(self.group["topic_id"], member["id"])]
        self.assertIsNone(turn.request_id)

        session["status"] = "idle"
        self.relay.handle_event("core.session_updated", {"session": session})
        update, synced = self.host.take("core.update_session")
        self.assertEqual(update, {"session_id": session_id, "permission_mode": None})
        self.assertEqual(self.host.requests, [])
        synced(True, {"permission_mode": None}, None)
        sent = self.accept(member)
        self.assertIn("继续当前工作", sent["prompt"])
        self.assertNotIn("permission_mode", sent)
        self.assertIsNone(session["permission_mode"])

    def test_clear_keeps_summary_usage_explicit_quote_and_preview(self):
        gid = self.group_id
        worker = self.member("开发")
        mid, sid = worker["id"], worker["session_id"]
        quoted = self.store.append_message(gid, "user", "你", "显式引用")
        self.store.reset_member_session(mid, "交接进度", quoted["id"])
        self.store.update_member(mid, session_id=sid)
        self.relay.post_message(gid, "@开发 旧任务")
        self.assertNotIn("reset_member", self.accept(worker)["prompt"])
        old = self.finish(worker, "旧任务回复")
        self.store.update_member(mid, delegated_thinking_level="low")
        self.relay.usages[sid] = {"session_total": {"total_tokens": 123}}
        watchdog = self.store.append_message(gid, "system", "群聊看门狗", "待关注")
        key = (self.group["topic_id"], mid)
        self.relay._seen_ahead[key] = {old["id"]}
        caches = [self.relay._option_waiters, self.relay._pending_option_sync, self.relay._queued_option_writeback]
        for cache in caches:
            cache[sid] = {}
        with patch.object(self.host, "forget_session_unread") as forget:
            result = self.relay.reset_member_context(gid, mid, actor_name="规划", reason="切换任务")
            forget.assert_called_once_with(sid)
        self.assertNotIn(key, self.relay._seen_ahead)
        self.assertFalse(any(sid in cache for cache in caches))
        self.assertEqual(result["reset_targets"], ["开发"])
        self.assertEqual(self.relay.group_token_total(gid), 123)
        self.assertIsNone(self.store.member_for_session(sid))
        self.assertEqual(self.store.get_message(old["id"])["session_id"], sid)
        member = self.store.get_member(mid)
        for field in ("session_id", "identity_prompt_hash", "delegated_thinking_level"):
            self.assertIsNone(member[field])
        self.assertFalse(member["prompt_seeded"])
        self.assertIs(member["skip_history_restore"], True)
        self.assertEqual(member["last_seen_msg_id"], watchdog["id"])
        group = self.store.get_group(gid)
        self.assertEqual((group["summary"], group["summary_until_msg_id"]), ("交接进度", quoted["id"]))
        for row in (self.store.list_groups()[0], self.store.topic_messages_summary(gid)[0]):
            self.assertEqual(row["last_message_preview"], "待关注")
        self.assertEqual(self.store.context_messages(gid, "", old["id"]), [watchdog])
        again = self.relay.reset_member_context(gid, mid)
        self.assertFalse(again["reset"])
        self.assertEqual(again["skipped_targets"], ["开发"])
        notice, = self.store.list_messages(gid, after_id=watchdog["id"])
        self.assertEqual((notice["sender_type"], notice["sender_name"]), ("system", "上下文重置"))
        for text in ("规划", "开发", "切换任务"):
            self.assertIn(text, notice["content"])
        self.relay.post_message(gid, "@开发 新任务", reply_to_msg_id=quoted["id"])
        _, created = self.host.take("core.create_session")
        created(True, {"id": "fresh"}, None)
        prompt = self.accept(worker)["prompt"]
        for text in ("交接进度", "显式引用", "新任务"):
            self.assertIn(text, prompt)
        self.assertNotIn("旧任务回复", prompt)
        self.assertIs(self.store.get_member(mid)["skip_history_restore"], False)

    def test_clear_zero_cursor_filters_completed_history_and_keeps_late_round_robin_messages(self):
        gid = self.group_id
        worker = self.member("开发")
        mid = worker["id"]
        late = self.store.append_message(gid, "member", "甲", "晚完成", sender_id="a", status="streaming")
        run = self.store.create_run(gid, late["id"], "round_robin")
        self.store.update_message(late["id"], relay_run_id=run["id"])
        self.store.append_message(gid, "member", "开发", "旧结果", sender_id=mid, session_id=worker["session_id"])
        self.store.append_message(gid, "user", "你", "旧背景", relay_run_id=run["id"])
        self.relay.reset_member_context(gid, mid)
        self.assertEqual(self.store.get_member(mid)["last_seen_msg_id"], 0)
        self.assertFalse(self.store.run_context_messages(gid, run["id"], mid, 0))
        self.store.update_message(late["id"], status="completed")
        self.store.append_message(gid, "user", "你", "新背景", relay_run_id=run["id"])
        messages = self.store.run_context_messages(gid, run["id"], mid, 0)
        self.assertEqual([m["content"] for m in messages], ["晚完成", "新背景"])
        self.relay.post_message(gid, "@开发 新任务")
        _, created = self.host.take("core.create_session")
        created(True, {"id": "fresh"}, None)
        prompt = self.accept(worker)["prompt"]
        self.assertNotIn("[恢复话题历史]", prompt)
        self.assertNotIn("旧背景", prompt)

    def test_round_robin_delivers_late_reply_once_when_direct_task_precedes_reset(self):
        self.check_late_reply_after_direct_task(reset_first=False)

    def test_round_robin_delivers_late_reply_once_when_direct_task_follows_reset(self):
        self.check_late_reply_after_direct_task(reset_first=True)

    def check_late_reply_after_direct_task(self, *, reset_first):
        a, b, c = self.member("甲"), self.member("乙"), self.member("丙")
        run = self.relay.post_message(self.group_id, "@all 共同任务")["relay_run_id"]
        self.accept(a)
        self.finish(a, "甲的旧回复")
        self.accept(b)
        self.store.append_message(self.group_id, "user", "你", "重置前已完成的背景", relay_run_id=run)

        if reset_first:
            self.relay.reset_member_context(self.group_id, a["id"])
        self.relay.post_message(self.group_id, "@甲 独立任务")
        if reset_first:
            _, created = self.host.take("core.create_session")
            created(True, {"id": "fresh"}, None)
        self.accept(a)
        self.finish(a, "独立任务完成")
        if not reset_first:
            self.relay.reset_member_context(self.group_id, a["id"])

        late = self.finish(b, "乙的晚完成结论")
        self.accept(c)
        self.finish(c, "@甲 请汇总")
        if not reset_first:
            _, created = self.host.take("core.create_session")
            created(True, {"id": "fresh"}, None)
        cursor = self.store.get_member(a["id"])["last_seen_msg_id"]
        self.assertGreater(cursor, late["id"])
        pending = self.store.run_context_messages(self.group_id, run, a["id"], cursor)
        self.assertEqual(pending[0]["id"], late["id"])
        prompt = self.accept(a)["prompt"]
        self.assertEqual(prompt.count("乙的晚完成结论"), 1, prompt)
        self.assertLess(prompt.index("乙的晚完成结论"), prompt.index("请汇总"))
        self.assertNotIn("重置前已完成的背景", prompt)
        self.assertNotIn("甲的旧回复", prompt)
        self.assertNotIn("独立任务完成", prompt)
        remaining = self.store.run_context_messages(self.group_id, run, a["id"], cursor)
        self.assertNotIn(late["id"], [m["id"] for m in remaining])
        self.finish(a, "@丙 请确认")
        self.accept(c)
        self.finish(c, "@甲 再次汇总")
        self.assertNotIn("乙的晚完成结论", self.accept(a)["prompt"])

    def test_clear_aggregate_rejects_creating_slot_and_busy_bindings_before_any_change(self):
        mid = self.member("开发")["id"]
        self.store.update_member(mid, max_concurrency=3)
        self.relay.post_message(self.group_id, "@开发-2 新任务")
        _, created = self.host.take("core.create_session")
        with self.assertRaisesRegex(ValueError, "开发-2 忙碌"):
            self.relay.reset_member_context(self.group_id, mid)
        self.assertIsNotNone(self.store.member_for_session("session-开发"))
        created(True, {"id": "second"}, None)
        self.accept(self.store.get_member(mid), 2)
        self.finish(self.store.get_member(mid), "已完成", 2)
        for status in ("running", "idle"):
            session = self.host.sessions["second"]
            session["status"] = status
            self.relay.handle_event("core.session_updated", {"session": session})
            if status == "running":
                with self.assertRaisesRegex(ValueError, "忙碌"):
                    self.relay.reset_member_context(self.group_id, mid)
        for pending in (self.relay.approvals, self.relay.questions, self.relay.host_queues):
            pending["second"] = [{"id": "q"}] if pending is self.relay.host_queues else {}
            with self.assertRaisesRegex(ValueError, "忙碌"):
                self.relay.reset_member_context(self.group_id, mid)
            self.assertIsNotNone(self.store.member_for_session("session-开发"))
            del pending["second"]
        result = self.relay.reset_member_context(self.group_id, mid)
        self.assertEqual(result["reset_targets"], ["开发-1", "开发-2"])
        self.assertEqual(result["skipped_targets"], ["开发-3"])
        self.assertEqual(self.store.session_bindings, {})

    def test_lead_clear_preserves_pending_returns_and_runs_them_in_new_session(self):
        lead, first, last = self.member("规划", lead=True), self.member("甲"), self.member("乙")
        run_id = self.relay.post_message(self.group_id, "分工")["relay_run_id"]
        self.accept(lead)
        self.finish(lead, "@甲 构建\n@乙 文档")
        self.accept(first)
        self.accept(last)
        self.finish(first, "构建完成")
        before = self.store.get_run(run_id)
        self.relay.reset_member_context(self.group_id, lead["id"])
        self.assertEqual(before, self.store.get_run(run_id))
        self.finish(last, "文档完成")
        _, created = self.host.take("core.create_session")
        created(True, {"id": "new-lead"}, None)
        prompt = self.accept(lead)["prompt"]
        for text in ("构建完成", "文档完成", "[接力汇回]"):
            self.assertIn(text, prompt)

    def test_active_lead_must_target_own_slot_for_scheduled_clear(self):
        lead = self.member("规划", lead=True)
        mid, sid = lead["id"], lead["session_id"]
        self.store.update_member(mid, max_concurrency=2)
        self.relay.post_message(self.group_id, "@规划-1 开始")
        self.accept(lead, 1)
        for slot, caller in ((None, sid), (1, None), (1, "other")):
            with self.assertRaisesRegex(ValueError, "忙碌"):
                self.relay.reset_member_context(self.group_id, mid, slot, caller_session_id=caller)
        self.assertIsNone(next(iter(self.relay.turns.values())).pending_reset)
        result = self.relay.reset_member_context(self.group_id, mid, 1, caller_session_id=sid)
        self.assertTrue(result["scheduled"])
        self.finish(lead, "本轮结束", 1)
        self.assertIsNone(self.store.member_for_session(sid))

    def test_lead_scheduled_clear_blocks_steer_queue_and_watchdog_until_finish(self):
        gid = self.group_id
        lead, worker = self.member("规划", lead=True), self.member("开发")
        sid = lead["session_id"]
        self.relay.post_message(gid, "原任务")
        self.accept(lead)
        turn = next(iter(self.relay.turns.values()))
        for pending in (self.relay.host_queues, self.relay.questions, self.relay.approvals, self.relay.follow_ups):
            pending[sid] = [{"id": "q"}] if pending is self.relay.host_queues else turn
            with self.assertRaisesRegex(ValueError, "忙碌"):
                self.relay.reset_member_context(gid, lead["id"], caller_session_id=sid)
            self.assertIsNone(turn.pending_reset)
            del pending[sid]
        result = self.relay.reset_member_context(gid, lead["id"], caller_session_id=sid, actor_name="规划")
        self.assertEqual((result["reset"], result["scheduled"], result["when"]), (False, True, "after_turn"))
        self.relay.post_message(gid, "@规划 新请求", delivery_mode="steer")
        self.relay.post_message(gid, "@规划 排队")
        self.relay.post_message(gid, "@开发 检查")
        self.accept(worker)
        self.finish(worker, "")
        self.assertEqual(len(self.relay.queued_for_member(gid, lead["id"])), 3)
        self.assertFalse(self.host.requests)
        self.assertIsNotNone(self.store.member_for_session(sid))
        self.finish(lead, "原任务已完成")
        self.assertIsNone(self.store.member_for_session(sid))
        _, created = self.host.take("core.create_session")
        created(True, {"id": "new-lead"}, None)
        self.assertIn("新请求", self.accept(lead)["prompt"])

    def test_lead_scheduled_clear_is_cancelled_on_failure_cancel_rebind_or_archive(self):
        for case in ("failed", "cancelled", "rebind", "group", "topic"):
            with self.subTest(case=case):
                gid = self.store.create_group(case, "ws")["id"]
                mid = self.store.add_member(gid, "规划", "runner", is_lead=True)["id"]
                self.store.update_member(mid, session_id=case)
                self.host.sessions[case] = {"status": "idle"}
                self.relay.post_message(gid, "任务")
                self.accept(self.store.get_member(mid))
                self.relay.reset_member_context(gid, mid, caller_session_id=case)
                turn = next(t for t in self.relay.turns.values() if t.group_id == gid)
                if case == "rebind":
                    self.store.update_member(mid, session_id="replacement")
                elif case == "group":
                    self.store.update_group(gid, archived=True)
                elif case == "topic":
                    self.store.archive_topic(gid, turn.topic_id)
                self.relay._finish(turn, case if case in ("failed", "cancelled") else "completed")
                self.assertIsNone(turn.pending_reset)
                self.assertIsNotNone(self.store.member_for_session("replacement" if case == "rebind" else case))
                self.assertFalse(any(m["sender_name"] == "上下文重置" for m in
                                     self.store.list_messages(gid, topic_id=turn.topic_id)))
                if case in ("topic", "group"):
                    with self.assertRaisesRegex(ValueError, "归档"):
                        self.relay.reset_member_context(gid, mid, topic_id=turn.topic_id)

    def test_context_cursor_keeps_late_completed_replies_and_usage_reset(self):
        a, b = self.member("a"), self.member("b")
        self.relay.post_message(self.group_id, "@a 保持运行")
        self.accept(a)
        self.relay.post_message(self.group_id, "@b 较新的消息")
        prompt = self.accept(b)["prompt"]
        self.assertIn("较新的消息", prompt)
        self.assertNotIn("[你] @a 保持运行", prompt)
        self.finish(b, "B 的第一条回复")
        delayed = self.finish(a, "晚完成的 A 回复")
        last = self.relay.post_message(self.group_id, "@b 再检查")
        prompt = self.accept(b)["prompt"]
        self.assertEqual(prompt, "[你] @b 再检查")
        self.assertNotIn("晚完成的 A 回复", prompt)
        self.assertNotIn("较新的消息", prompt)
        self.assertNotIn("B 的第一条回复", prompt)
        self.finish(b, "已检查")
        self.assertEqual(self.store.get_member(b["id"])["last_seen_msg_id"], last["id"])

        # 显式引用晚完成的 A 回复时，精准只附带该引用消息。
        quoted = self.relay.post_message(self.group_id, "@b 按这条继续", reply_to_msg_id=delayed["id"])
        quoted_prompt = self.accept(b)["prompt"]
        self.assertEqual(quoted_prompt, "[引用 a] 晚完成的 A 回复\n\n[你] @b 按这条继续")
        self.finish(b, "已按引用处理")
        self.assertEqual(self.store.get_member(b["id"])["last_seen_msg_id"], quoted["id"])

        self.relay.handle_event("core.usage_updated", {"session_id": b["session_id"], "usage": {
            "context": {"used_tokens": 75, "window_tokens": 100},
            "session_total": {"total_tokens": 789},
        }})
        self.assertEqual(self.relay.member_state(b)["context_percent"], 75)
        self.assertEqual(self.relay.group_token_total(self.group_id), 789)
        self.relay.reset_member(b["id"])
        summary = self.accept(b)
        self.assertIn("交接摘要", summary["prompt"])
        turn = self.relay.turns[(self.group["topic_id"], b["id"])]
        self.event(turn.session_id, turn.request_id, "assistant_delta", text="已完成工作的交接")
        self.event(turn.session_id, turn.request_id, "completed", summary="完成")
        member = self.store.get_member(b["id"])
        self.assertIsNone(member["session_id"])
        self.assertFalse(member["prompt_seeded"])
        group = self.store.get_group(self.group_id)
        self.assertEqual(group["summary"], "已完成工作的交接")
        self.assertGreaterEqual(group["summary_until_msg_id"], delayed["id"])
        self.assertEqual(self.relay.group_token_total(self.group_id), 789)

    def test_directed_delivery_trims_planner_analysis_and_isolates_turns(self):
        names = ["agy 规划者", "codex执行者", "审查员"]
        # 1. 前置分析 + 分割线 + 派单：只保留派单段
        handoff = (
            "| 任务面板 | layers | square-kanban |\n\n"
            "所有 7 个左栏入口零重复。\n\n---\n\n"
            "@codex执行者[medium] 请按以上方案落地：\n1. 修改 icons.rs\n2. 运行测试"
        )
        self.assertEqual(
            extract_directed_content(handoff, "codex执行者", names),
            "@codex执行者[medium] 请按以上方案落地：\n1. 修改 icons.rs\n2. 运行测试",
        )
        # 2. 一条消息分别派单给两位成员：互不干扰
        split_msg = "背景总结\n\n@codex执行者 实现接口\n\n@审查员 复核权限"
        self.assertEqual(extract_directed_content(split_msg, "codex执行者", names), "@codex执行者 实现接口")
        self.assertEqual(extract_directed_content(split_msg, "审查员", names), "@审查员 复核权限")
        # 3. 同行并列点名：双方都收到共同指令
        joint_msg = "前置说明\n\n@codex执行者 @审查员 一起核对发布清单"
        self.assertEqual(extract_directed_content(joint_msg, "codex执行者", names), "@codex执行者 @审查员 一起核对发布清单")
        self.assertEqual(extract_directed_content(joint_msg, "审查员", names), "@codex执行者 @审查员 一起核对发布清单")
        # 4. 句尾点名无后文：回退到当前段落，不发空壳也不带前置分析
        trailing = "先汇报给用户的分析。\n\n---\n\n请把按钮改成蓝色，辛苦 @codex执行者"
        self.assertEqual(extract_directed_content(trailing, "codex执行者", names), "请把按钮改成蓝色，辛苦 @codex执行者")
        # 5. 代码块中的 @其他成员 不截断当前指令段
        with_code = "分析。\n\n@codex执行者 请保留示例代码：\n```text\n@审查员 示例行\n```\n然后跑测试。"
        self.assertEqual(
            extract_directed_content(with_code, "codex执行者", names),
            "@codex执行者 请保留示例代码：\n```text\n@审查员 示例行\n```\n然后跑测试。",
        )

        # 定向派单只发送被点名的分段，任务结束后自动汇回规划者。
        planner = self.member("agy 规划者", lead=True)
        worker = self.member("codex执行者", session=False)
        self.relay.post_message(self.group_id, "先分析一下三个图标怎么改")
        self.accept(planner)
        self.finish(planner, "方案对比表：旧图标有重复，建议改 Lucide。")

        self.relay.post_message(self.group_id, "好，按这个方案派下去")
        self.accept(planner)
        self.finish(planner, handoff)

        created, cb = self.host.take("core.create_session")
        self.assertEqual(created["title"], "请按以上方案落地： 1. 修改 icons.rs 2. 运行测试")
        cb(True, {"id": "worker-session"}, None)
        worker_prompt = self.accept(worker)["prompt"]
        self.assertIn("@codex执行者[medium] 请按以上方案落地", worker_prompt)
        self.assertNotIn("先分析一下三个图标怎么改", worker_prompt.split("\n---\n")[-1])
        self.assertNotIn("方案对比表", worker_prompt)
        self.assertNotIn("好，按这个方案派下去", worker_prompt)
        self.assertNotIn("[引用", worker_prompt)
        self.assertNotIn("所有 7 个左栏入口零重复", worker_prompt)
        worker_reply = self.finish(worker, "新版已打包：dist/Tether.app")
        return_prompt = self.accept(planner)["prompt"]
        self.assertIn("[接力汇回]", return_prompt)
        self.assertIn(worker_reply["content"], return_prompt)
        self.finish(planner, "接力已结束")

        # 二次直接找规划者（未引用），不会把中间执行者的整段汇报灌过去
        self.relay.post_message(self.group_id, "@agy 规划者 帮我覆盖安装")
        second_prompt = self.accept(planner)["prompt"]
        self.assertEqual(second_prompt, "[你] @agy 规划者 帮我覆盖安装")
        self.assertNotIn("dist/Tether.app", second_prompt)
        self.finish(planner, "已完成覆盖安装")

        # 显式引用执行者回复时，精准只带上那条被引用消息
        self.relay.post_message(self.group_id, "@agy 规划者 确认签名", reply_to_msg_id=worker_reply["id"])
        quoted_prompt = self.accept(planner)["prompt"]
        self.assertEqual(
            quoted_prompt,
            "[引用 codex执行者] 新版已打包：dist/Tether.app\n\n[你] @agy 规划者 确认签名",
        )

    def test_summary_includes_all_unsummarized_messages(self):
        member = self.member("summary")
        history = [
            self.store.append_message(self.group_id, "user", "你", f"协作记录 {index:02}")
            for index in range(18)
        ]
        self.store.update_member(member["id"], last_seen_msg_id=history[2]["id"])
        self.relay.reset_member(member["id"])
        prompt = self.accept(member)["prompt"]
        for message in history:
            self.assertIn(message["content"], prompt)
        turn = self.relay.turns[(self.group["topic_id"], member["id"])]
        self.event(turn.session_id, turn.request_id, "assistant_delta", text="截至已送达消息的摘要")
        self.event(turn.session_id, turn.request_id, "completed", summary="完成")
        group = self.store.get_group(self.group_id)
        self.assertEqual(group["summary_until_msg_id"], history[-1]["id"])
        self.assertEqual(
            self.store.context_messages(self.group_id, member["id"], group["summary_until_msg_id"]),
            [],
        )


    def test_parallel_slots_isolate_segments_and_route_quoted_reply(self):
        member = self.store.add_member(self.group_id, "执行者", "runner", max_concurrency=3, is_lead=True)
        self.host.runners["runner"] = {"default_model": "model",
                                       "model_thinking_levels": {"model": ["high", "xhigh"]}}
        self.relay.post_message(self.group_id, "@执行者[high] 修复构建\n@执行者【xhigh】核对文档\n@执行者-1 发布说明")
        turns = {turn.instance_slot: turn for turn in self.relay.turns.values()}
        self.assertEqual(set(turns), {1, 2, 3})
        requests = [self.host.take("core.create_session") for _ in range(3)]
        for index, (task, slot, level) in enumerate((
            ("修复构建", 2, "high"), ("核对文档", 3, "xhigh"), ("发布说明", 1, "xhigh"),
        )):
            create, created = requests[index]
            self.assertEqual(create["title"], task)
            created(True, {"id": f"槽位{slot}"}, None)
            params, accepted = self.host.take("core.send_prompt")
            self.assertEqual(params.get("thinking_level"), level)
            self.assertIn(f"你是「执行者-{slot}」（角色模板：执行者）", params["prompt"])
            self.assertIn("最多 3 个任务", params["prompt"])
            self.assertTrue(params["prompt"].endswith(task))
            for other in {"修复构建", "核对文档", "发布说明"} - {task}:
                self.assertNotIn(other, params["prompt"])
            accepted(True, {"request_id": f"轮次{slot}"}, None)
        self.relay.post_message(self.group_id, "@执行者-4", reply_to_msg_id=turns[2].message_id)
        self.event("槽位2", "轮次2", "assistant_delta", text="构建完成")
        self.relay.post_message(
            self.group_id, "继续核对", reply_to_msg_id=turns[2].message_id, delivery_mode="queue",
        )
        self.assertEqual(len(self.relay.turns), 3)
        params, queued = self.host.take("core.submit_follow_up")
        self.assertEqual(params["session_id"], "槽位2")
        self.assertIn("[引用 执行者-2] 构建完成", params["prompt"])
        self.assertIn("继续核对", params["prompt"])
        queued(True, {"outcome": "queued", "queued_id": "后续轮次"}, None)
        self.event("槽位2", "轮次2", "completed")
        self.event("槽位2", "后续轮次", "prompt", sender=params["sender"])
        self.relay.stop_member(self.group_id, member["id"], 3)
        self.assertEqual(self.host.take("core.cancel_request")[0]["request_id"], "轮次3")
        self.assertEqual({turn.instance_slot for turn in self.relay.turns.values()}, {1, 2})

    def test_bare_mentions_use_free_slots_and_queue_when_all_busy(self):
        member = self.store.add_member(self.group_id, "执行者", "runner", max_concurrency=2)
        for slot in (1, 2):
            instance = self.store.get_or_create_instance(member["id"], slot)
            self.store.update_instance(instance["id"], session_id=f"槽位{slot}")
            self.host.sessions.setdefault(f"槽位{slot}", {"id": f"槽位{slot}", "status": "idle"})
            self.relay.post_message(self.group_id, f"@执行者 第{slot}项")
            params, accepted = self.host.take("core.send_prompt")
            self.assertEqual(params["session_id"], f"槽位{slot}")
            accepted(True, {"request_id": f"轮次{slot}"}, None)
        queued = self.relay.post_message(self.group_id, "@执行者 后续任务", delivery_mode="queue")
        params, accepted = self.host.take("core.submit_follow_up")
        self.assertEqual((params["session_id"], params["mode"]), ("槽位1", "queue"))
        self.assertIn("后续任务", params["prompt"])
        accepted(True, {"outcome": "queued", "queued_id": "后续轮次"}, None)
        dispatch, = queued["dispatches"]
        self.assertEqual((dispatch["target"], dispatch["delivery"], dispatch["queued_count"]), ("执行者-1", "queued", 1))

    def test_round_robin_uses_slot_one_and_automatic_relay_ignores_self(self):
        worker = self.store.add_member(self.group_id, "执行者", "runner", max_concurrency=3)
        lead = self.member("规划者")
        self.relay.post_message(self.group_id, "@all 汇报")
        _, created = self.host.take("core.create_session")
        created(True, {"id": "槽位1"}, None)
        _, accepted = self.host.take("core.send_prompt")
        accepted(True, {"request_id": "轮次1"}, None)
        turn = self.relay.turns[(self.group["topic_id"], f"{worker['id']}#1")]
        self.event("槽位1", "轮次1", "assistant_delta",
                   text="@执行者-1 自己\n@执行者 自己\n@规划者 检查\n@执行者-2 测试")
        self.event("槽位1", "轮次1", "completed")
        self.assertEqual(self.store.get_message(turn.message_id)["mentions"], ["规划者", "执行者-2"])
        self.assertEqual({turn.member_id for turn in self.relay.turns.values()}, {lead["id"]})
        self.accept(lead)
        self.finish(lead, "检查完成")
        _, created = self.host.take("core.create_session")
        created(True, {"id": "槽位2"}, None)
        params, accepted = self.host.take("core.send_prompt")
        self.assertEqual(params["session_id"], "槽位2")
        self.assertTrue(params["prompt"].endswith("[执行者-1] @执行者-2 测试"))
        self.assertNotIn("自己", params["prompt"])
        accepted(True, {"request_id": "轮次2"}, None)
        self.event("槽位2", "轮次2", "completed")
        self.assertFalse(self.relay.turns)
        self.assertFalse(self.host.requests)
        self.assertEqual([row["slot_index"] for row in self.store.list_member_instances(self.group_id)], [1, 2])

    def test_parallel_topics_isolate_lead_workers_returns_and_stop(self):
        lead = self.member("Lead", lead=True)
        worker = self.member("执行者")
        first = self.group["topic_id"]
        left = self.relay.post_message(self.group_id, "甲的任务")
        self.accept(lead)
        second = self.relay.start_new_topic(self.group_id)["topic_id"]
        for member in (lead, worker):
            sid = f'{member["session_id"]}-乙'
            self.host.sessions[sid] = {"id": sid, "status": "idle"}
            self.store.update_execution(self.store.get_execution(member["id"], None, topic_id=second),
                                        session_id=sid)
        right = self.relay.post_message(self.group_id, "乙的任务")

        def accept(topic, member):
            execution = self.store.get_execution(member["id"], None, topic_id=topic)
            params, done = self.host.take("core.send_prompt")
            self.assertEqual(params["session_id"], execution["session_id"])
            done(True, {"request_id": str(len(self.store.list_messages(self.group_id))) + topic}, None)
            return params["prompt"]

        def finish(topic, member, text):
            turn = self.relay.turns[(topic, member["id"])]
            self.event(turn.session_id, turn.request_id, "assistant_delta", text=text)
            self.event(turn.session_id, turn.request_id, "completed")

        self.assertNotIn("甲的任务", accept(second, lead))
        self.assertIn((first, lead["id"]), self.relay.turns)
        for topic, label in ((first, "甲"), (second, "乙")):
            finish(topic, lead, f"@执行者 核对{label}")
            self.assertIn(f"核对{label}", accept(topic, worker))
        for topic, label, other in ((first, "甲", "乙"), (second, "乙", "甲")):
            finish(topic, worker, f"{label}的结论")
            prompt = accept(topic, lead)
            self.assertIn(f"{label}的结论", prompt)
            self.assertNotIn(f"{other}的结论", prompt)
            self.assertIn("[接力汇回]", prompt)
        self.assertEqual(self.relay.stop(self.group_id, topic_id=first), 1)
        self.assertEqual(self.store.get_run(left["relay_run_id"])["status"], "stopped")
        self.assertEqual(self.store.get_run(right["relay_run_id"])["status"], "active")
        self.assertNotIn((first, lead["id"]), self.relay.turns)
        self.assertIn((second, lead["id"]), self.relay.turns)
        finish(second, lead, "乙汇报")
        for topic, posted in ((first, left), (second, right)):
            rows = self.store.list_messages(self.group_id, topic_id=topic)
            self.assertEqual({row["relay_run_id"] for row in rows}, {posted["relay_run_id"]})
        self.assertEqual(self.store.get_run(right["relay_run_id"])["status"], "completed")

    def test_incompatible_archived_runner_or_model_rebuilds_session_with_history(self):
        for slot, previous_slot, old_runner, old_model in (
            (1, None, "old-runner", "required"),
            (None, 1, "runner", "old-model"),
        ):
            with self.subTest(slot=slot, old_runner=old_runner):
                group = self.store.create_group("兼容恢复", "workspace")
                gid, topic_id = group["id"], group["topic_id"]
                member = self.store.add_member(gid, "执行", "runner", model="required", max_concurrency=2 if slot else 1)
                if slot:
                    self.store.get_or_create_instance(member["id"], slot, topic_id=topic_id)
                execution = self.store.get_execution(member["id"], slot, topic_id=topic_id)
                sid = f"obsolete-{topic_id}"
                self.store.update_execution(execution, session_id=sid)
                self.host.sessions[sid] = {"id": sid, "runner_id": old_runner, "model": old_model, "status": "running"}
                self.store.append_message(gid, "member", "执行", "变更并发前的结果", sender_id=member["id"],
                                          instance_slot=previous_slot, session_id=sid)
                self.store.archive_topic(gid, topic_id)
                self.store.reopen_topic(gid, topic_id)
                self.relay.post_message(gid, "@执行-1 续问" if slot else "@执行 续问", topic_id=topic_id)
                create, created = self.host.take("core.create_session")
                self.assertEqual((create["runner_id"], create["model"]), ("runner", "required"))
                self.assertIsNone(self.store.member_for_session(sid))
                new_sid = f"replacement-{topic_id}"
                created(True, {"id": new_sid, "runner_id": "runner", "model": "required"}, None)
                dispatch, _ = self.host.take("core.send_prompt")
                self.assertEqual(dispatch["session_id"], new_sid)
                self.assertIn("变更并发前的结果", dispatch["prompt"])
                self.assertFalse(any(request[1].get("session_id") == sid for request in self.host.requests))

    def test_restored_history_keeps_only_own_task_segments_and_public_context(self):
        a = self.store.add_member(self.group_id, "甲", "runner", max_concurrency=2)
        b = self.store.add_member(self.group_id, "乙", "runner")
        topic_id = self.group["topic_id"]
        initial = self.store.append_message(self.group_id, "user", "你", "背景形成的自动标题")
        self.store.append_message(self.group_id, "user", "你", "公共背景材料")
        self.store.append_message(self.group_id, "user", "你", "@乙 只有乙处理的请求", mentions=["乙"])
        self.store.append_message(self.group_id, "member", "乙", "无点名的公共结论", sender_id=b["id"])
        split = self.relay.post_message(self.group_id, "@甲-1 目标槽位任务\n@甲-2 其他槽位任务")["id"]
        for slot in (1, 2):
            _, created = self.host.take("core.create_session")
            created(True, {"id": f"old-slot-{slot}"}, None)
            self.accept(a, slot)
            self.finish(a, f"槽位{slot}的公开结果", slot)
        cross = self.store.append_message(self.group_id, "user", "你", "@甲-1 目标成员任务\n@乙 乙的独立段落",
                                          mentions=["甲-1", "乙"])
        self.store.append_message(self.group_id, "user", "你", "仅回复给乙",
                                  reply_to_msg_id=self.store.latest_track_messages(self.group_id)[b["id"]]["id"])
        self.assertEqual(self.store.get_topic(topic_id)["title"], initial["content"])
        self.assertEqual(self.store.get_message(split)["content"], "@甲-1 目标槽位任务\n@甲-2 其他槽位任务")
        self.assertEqual(cross["mentions"], ["甲-1", "乙"])
        self.store.archive_topic(self.group_id, topic_id)
        self.store.reopen_topic(self.group_id, topic_id)
        self.host.sessions.pop("old-slot-1")
        self.relay.handle_event("core.session_deleted", {"session_id": "old-slot-1"})
        self.relay.post_message(self.group_id, "@甲-1 恢复旧任务")
        _, created = self.host.take("core.create_session")
        created(True, {"id": "new-slot-1"}, None)
        prompt, _ = self.host.take("core.send_prompt")
        for text in ("公共背景材料", "无点名的公共结论", "目标槽位任务", "目标成员任务", "恢复旧任务"):
            self.assertIn(text, prompt["prompt"])
        for text in ("其他槽位任务", "只有乙处理的请求", "乙的独立段落", "仅回复给乙"):
            self.assertNotIn(text, prompt["prompt"])
        self.assertNotIn(initial["content"], prompt["prompt"].split("#### 成员")[0])
        self.assertIn(f"`topic_id={topic_id}`", prompt["prompt"])
        self.assertIn("显式传入当前 `topic_id`", prompt["prompt"])
        self.store.update_topic(topic_id, title="人工标题")
        group = self.store.get_group(self.group_id, topic_id)
        self.assertIn("人工标题", self.relay._identity_prompt(group, a))

    def test_instance_reset_summarizes_only_current_topic_and_preserves_other_slots(self):
        worker = self.store.add_member(self.group_id, "执行者", "runner", max_concurrency=2)
        self.store.append_message(self.group_id, "user", "你", "前一个话题")
        self.relay.start_new_topic(self.group_id)
        for slot in (1, 2):
            instance = self.store.get_or_create_instance(worker["id"], slot)
            self.store.update_instance(instance["id"], session_id=f"槽位{slot}")
            self.host.sessions.setdefault(f"槽位{slot}", {"id": f"槽位{slot}", "status": "idle"})
        current = self.store.append_message(self.group_id, "user", "你", "本话题决定")
        self.relay.handle_event("core.usage_updated", {
            "session_id": "槽位2", "usage": {"context": {"used_tokens": 30, "window_tokens": 100}},
        })
        self.assertEqual(self.relay.member_state(self.store.get_execution(worker["id"], 2))["context_percent"], 30)
        self.relay.reset_member(worker["id"], 2)
        prompt, accepted = self.host.take("core.send_prompt")
        self.assertEqual(prompt["session_id"], "槽位2")
        self.assertIn("本话题决定", prompt["prompt"])
        self.assertNotIn("前一个话题", prompt["prompt"])
        accepted(True, {"request_id": "总结"}, None)
        self.event("槽位2", "总结", "assistant_delta", text="当前话题摘要")
        self.event("槽位2", "总结", "completed")
        self.assertEqual(self.store.get_group(self.group_id)["summary"], "当前话题摘要")
        first = self.store.get_execution(worker["id"], 1)
        second = self.store.get_execution(worker["id"], 2)
        self.assertEqual(first["session_id"], "槽位1")
        self.assertIsNone(second["session_id"])
        self.assertEqual(second["last_seen_msg_id"], current["id"])
        self.relay.handle_event("core.session_deleted", {"session_id": "槽位1"})
        self.assertIsNone(self.store.get_execution(worker["id"], 1)["session_id"])

    def test_multi_segment_dispatch_queues_overflow_and_preserves_user_single_context(self):
        worker = self.store.add_member(self.group_id, "执行者", "runner", max_concurrency=2)

        self.relay.post_message(self.group_id, "背景：重构登录模块。\n@执行者 帮我修改 auth.rs")
        _, create_one = self.host.take("core.create_session")
        create_one(True, {"id": "槽位1"}, None)
        sent_one, accept_one = self.host.take("core.send_prompt")
        self.assertIn("背景：重构登录模块。", sent_one["prompt"])
        self.assertIn("帮我修改 auth.rs", sent_one["prompt"])
        accept_one(True, {"request_id": "单段"}, None)
        self.event("槽位1", "单段", "completed")

        self.relay.post_message(
            self.group_id,
            "@执行者 实现前端页面\n@执行者 编写后端接口\n@执行者 补齐集成测试",
        )
        sent_a, accept_a = self.host.take("core.send_prompt")
        _, create_two = self.host.take("core.create_session")
        create_two(True, {"id": "槽位2"}, None)
        sent_b, accept_b = self.host.take("core.send_prompt")
        self.assertEqual({sent_a["session_id"], sent_b["session_id"]}, {"槽位1", "槽位2"})
        self.assertIn("实现前端页面", sent_a["prompt"])
        self.assertNotIn("编写后端接口", sent_a["prompt"])
        self.assertIn("编写后端接口", sent_b["prompt"])
        self.assertNotIn("补齐集成测试", sent_b["prompt"])

        accept_a(True, {"request_id": "任务A"}, None)
        accept_b(True, {"request_id": "任务B"}, None)
        self.event("槽位1", "任务A", "completed")
        sent_c, accept_c = self.host.take("core.send_prompt")
        self.assertEqual(sent_c["session_id"], "槽位1")
        self.assertIn("补齐集成测试", sent_c["prompt"])
        self.assertNotIn("实现前端页面", sent_c["prompt"])
        accept_c(True, {"request_id": "任务C"}, None)
        self.event("槽位1", "任务C", "completed")
        self.event("槽位2", "任务B", "completed")
        self.assertFalse(self.relay.turns)

    def watchdog_messages(self):
        return [
            message for message in self.store.list_messages(self.group_id)
            if message["sender_type"] == "system"
        ]

    def test_watchdog_keeps_failure_text_and_wakes_lead_without_limit_in_same_run(self):
        lead = self.member("Lead", lead=True)
        worker = self.member("执行者")
        post = self.relay.post_message(self.group_id, "@执行者 检查")
        reason = "API 403: cloud safety boundary"
        for index in range(3):
            self.accept(worker)
            turn = self.relay.turns[(self.group["topic_id"], worker["id"])]
            self.event(turn.session_id, turn.request_id, "failed", message=f"  {reason}\n  {'x' * 300} ")
            failed = self.store.get_message(turn.message_id)
            self.assertEqual(failed["status"], "failed")
            self.assertTrue(failed["tool_hint"].startswith(reason + " "))
            self.assertEqual(len(failed["tool_hint"]), 240)
            self.assertTrue(failed["tool_hint"].endswith("…"))
            prompt = self.accept(lead)["prompt"]
            self.assertIn(f"执行者：{reason}", prompt)
            if index < 2:
                self.finish(lead, "@执行者 重试")
            else:
                self.finish(lead, "已处理")
        notes = self.watchdog_messages()
        self.assertEqual(len(notes), 3)
        self.assertEqual({item["relay_run_id"] for item in notes}, {post["relay_run_id"]})
        self.assertTrue(all("请 Lead Lead 判断是否继续接力。" in item["content"] for item in notes))
        self.assertFalse(any("已自动唤醒 Lead 两次" in item["content"] for item in notes))
        self.assertEqual(self.store.get_run(post["relay_run_id"])["watchdog_wakeups"], 3)
        self.assertEqual(self.host.requests, [])
        self.assertEqual(self.host.notices, [])

    def test_watchdog_reports_create_send_follow_up_and_persistence_errors(self):
        for index, method in enumerate((
            "core.create_session", "core.send_prompt", "core.submit_follow_up", "core.request_persistence_failed",
        )):
            with self.subTest(method=method):
                worker = self.member(f"执行者{index}", session=method != "core.create_session", lead=index == 0)
                if method == "core.submit_follow_up":
                    self.host.sessions[worker["session_id"]]["status"] = "running"
                self.relay.post_message(self.group_id, f"@{worker['display_name']} 开始", delivery_mode="steer")
                turn = self.relay.turns[(self.group["topic_id"], worker["id"])]
                reason = f"{method} 原始错误"
                if method == "core.request_persistence_failed":
                    self.accept(worker)
                    self.relay.handle_event(method, {
                        "session_id": turn.session_id, "request_id": turn.request_id, "message": reason,
                    })
                else:
                    _, rejected = self.host.take(method)
                    rejected(False, None, {"message": f" {reason} "})
                self.assertEqual(self.store.get_message(turn.message_id)["tool_hint"], reason)
                self.assertIn(reason, self.watchdog_messages()[-1]["content"])
                if index == 0:
                    self.assertEqual(self.host.requests, [])
                    self.assertIn("Lead 需要关注", self.host.notices[-1])
                    self.store.update_member(worker["id"], is_lead=False)
                else:
                    self.assertIn(reason, self.host.notices[-1])

    def test_auto_return_waits_for_parallel_jobs_and_empty_reply_still_warns(self):
        lead, first, last = self.member("Lead", lead=True), self.member("甲"), self.member("乙")
        run_id = self.relay.post_message(self.group_id, "请分派")["relay_run_id"]
        self.accept(lead)
        self.finish(lead, "@甲 处理第一项\n@乙 处理第二项")
        self.accept(first)
        self.accept(last)
        first_reply = "第一项完成\n补充第一项细节"
        last_reply = "第二项完成\n补充第二项细节"
        self.finish(last, last_reply)
        self.assertEqual(self.host.requests, [])
        self.assertEqual(self.watchdog_messages(), [])
        self.finish(first, first_reply)
        prompt = self.accept(lead)["prompt"]
        self.assertIn(f"[甲] {first_reply}", prompt)
        self.assertIn(f"[乙] {last_reply}", prompt)
        self.assertIn("[接力汇回]", prompt)
        run = self.store.get_run(run_id)
        self.assertEqual((run["watchdog_wakeups"], run["auto_returns"]), (0, 1))
        self.assertEqual(self.watchdog_messages(), [])
        self.finish(lead, "两项已结束")
        direct_run = self.relay.post_message(self.group_id, "@甲 核对")["relay_run_id"]
        self.accept(first)
        self.finish(first, "")
        self.assertIn("回复为空", self.accept(lead)["prompt"])
        self.assertIn("回复为空", self.watchdog_messages()[-1]["content"])
        run = self.store.get_run(direct_run)
        self.assertEqual((run["watchdog_wakeups"], run["auto_returns"]), (1, 0))

    def test_auto_return_delivers_only_new_replies_across_four_waves(self):
        lead, worker = self.member("Lead", lead=True), self.member("执行者")
        run_id = self.relay.post_message(self.group_id, "请分四轮核对")["relay_run_id"]
        self.accept(lead)
        old_replies = []
        for wave in range(1, 5):
            self.finish(lead, f"@执行者 开始第 {wave} 轮")
            self.accept(worker)
            reply = f"第 {wave} 轮核对结果"
            self.finish(worker, reply)
            prompt = self.accept(lead)["prompt"]
            self.assertEqual(prompt.count(reply), 1)
            for old in old_replies:
                self.assertNotIn(old, prompt)
            old_replies.append(reply)
        self.finish(lead, "四轮核对已结束")
        run = self.store.get_run(run_id)
        self.assertEqual((run["status"], run["watchdog_wakeups"], run["auto_returns"]), ("completed", 0, 4))
        self.assertEqual(self.watchdog_messages(), [])

    def test_auto_return_combines_slot_replies_and_attachments(self):
        self.host.runners = {"runner": {"supports_images": True}}
        lead = self.member("Lead", lead=True)
        worker = self.store.add_member(self.group_id, "执行者", "runner", max_concurrency=2)
        for slot in (1, 2):
            instance = self.store.get_or_create_instance(worker["id"], slot)
            self.store.update_instance(instance["id"], session_id=f"槽位{slot}")
            self.host.sessions.setdefault(f"槽位{slot}", {"id": f"槽位{slot}", "status": "idle"})
        post = self.relay.post_message(self.group_id, "请核对截图", images=[PNG])
        self.accept(lead)
        self.finish(lead, "@执行者-1 核对内容\n@执行者-2 核对排版")
        for slot in (1, 2):
            self.assertEqual(len(self.accept(worker, slot)["images"]), 1)
        self.finish(worker, "内容核对完成", slot=1)
        result = mcp.call_tool(self.host, {
            "tool_name": "post_group_message",
            "caller": "槽位2",
            "arguments": {
                "group_id": self.group_id,
                "reply_to_msg_id": post["id"], "images": [{**PNG, "filename": "标注.png"}],
            },
        })
        self.assertEqual(self.host.requests, [])
        self.finish(worker, "", slot=2)
        annotated = result["structured_content"]["message"]
        handoff = self.accept(lead)
        self.assertIn("[执行者-1] 内容核对完成", handoff["prompt"])
        self.assertIn("[执行者-2] [图片: 标注.png]", handoff["prompt"])
        self.assertCountEqual(
            [(image["name"], image["path"]) for image in handoff["images"]],
            [(image["filename"], image["path"]) for message in (post, annotated) for image in message["images"]],
        )

    def test_auto_return_queues_for_busy_lead_without_skipping_earlier_replies(self):
        lead, first, last = self.member("Lead", lead=True), self.member("甲"), self.member("乙")
        self.relay.post_message(self.group_id, "请分派")
        self.accept(lead)
        self.finish(lead, "@甲 核对构建\n@乙 核对文档")
        self.accept(first)
        self.accept(last)
        self.finish(first, "构建核对完成")
        self.relay.post_message(self.group_id, "@Lead 回答另一个问题")
        self.accept(lead)
        self.finish(last, "文档核对完成")

        params, queued = self.host.take("core.submit_follow_up")
        self.assertEqual(params["mode"], "queue")
        self.assertIn("[甲] 构建核对完成", params["prompt"])
        self.assertIn("[乙] 文档核对完成", params["prompt"])
        self.assertNotIn("另一个问题", params["prompt"])
        queued(True, {"outcome": "queued", "queued_id": "return"}, None)
        self.finish(lead, "已回答另一问题")
        self.event(lead["session_id"], "return", "prompt", sender=params["sender"])
        self.finish(lead, "@甲 核对测试")
        self.accept(first)
        self.finish(first, "测试核对完成")
        prompt = self.accept(lead)["prompt"]
        self.assertIn("[甲] 测试核对完成", prompt)
        self.assertNotIn("构建核对完成", prompt)
        self.assertNotIn("文档核对完成", prompt)
        self.assertEqual(self.watchdog_messages(), [])

    def test_auto_return_preserves_completed_work_after_member_stop_but_not_run_stop(self):
        lead, first, last = self.member("Lead", lead=True), self.member("甲"), self.member("乙")
        for stop_run in (False, True):
            with self.subTest(stop_run=stop_run):
                run_id = self.relay.post_message(self.group_id, "请分派")["relay_run_id"]
                self.accept(lead)
                self.finish(lead, "@甲 核对构建\n@乙 核对文档")
                self.accept(first)
                self.accept(last)
                completed = self.finish(first, "构建核对完成")
                active = self.relay.turns[(self.group["topic_id"], last["id"])]
                if stop_run:
                    result = mcp.call_tool(self.host, {
                        "tool_name": "stop_group_relay", "caller": "bot",
                        "arguments": {"group_id": self.group_id, "run_id": run_id},
                    })
                    self.assertEqual(result["structured_content"]["stopped"], 1)
                else:
                    self.relay.stop_member(self.group_id, last["id"])
                cancel, _ = self.host.take("core.cancel_request")
                self.assertEqual(cancel["request_id"], active.request_id)
                self.assertEqual(self.store.get_message(active.message_id)["status"], "cancelled")
                if not stop_run:
                    self.assertIn("[甲] 构建核对完成", self.accept(lead)["prompt"])
                    self.finish(lead, "汇总已完成的成果")
                run = self.store.get_run(run_id)
                self.assertEqual(run["status"], "stopped" if stop_run else "completed")
                self.assertEqual(run["auto_returns"], 0 if stop_run else 1)
                self.assertEqual(completed["id"] in run["lead_delivered"], not stop_run)
                self.assertEqual(self.host.requests, [])
        self.assertEqual(self.watchdog_messages(), [])

    def test_auto_return_waits_for_watchdog_lead_to_finish(self):
        lead, failed, worker = self.member("Lead", lead=True), self.member("甲"), self.member("乙")
        run_id = self.relay.post_message(self.group_id, "请分派")["relay_run_id"]
        self.accept(lead)
        self.finish(lead, "@甲 核对构建\n@乙 核对文档")
        self.accept(failed)
        self.accept(worker)
        active = self.relay.turns[(self.group["topic_id"], failed["id"])]
        self.event(active.session_id, active.request_id, "failed", message="构建检查失败")
        prompt = self.accept(lead)["prompt"]
        self.assertIn("构建检查失败", prompt)
        self.assertNotIn("[接力汇回]", prompt)
        self.finish(worker, "文档核对完成")
        self.assertEqual(self.host.requests, [])
        self.finish(lead, "记录失败原因")
        prompt = self.accept(lead)["prompt"]
        self.assertIn("[接力汇回]", prompt)
        self.assertIn("[乙] 文档核对完成", prompt)
        self.assertNotIn("构建检查失败", prompt)
        self.finish(lead, "汇报结果")
        run = self.store.get_run(run_id)
        self.assertEqual((run["status"], run["watchdog_wakeups"], run["auto_returns"]), ("completed", 1, 1))

    def test_cancelling_auto_return_does_not_redispatch_it(self):
        lead, worker = self.member("Lead", lead=True), self.member("执行者")
        sid = lead["session_id"]
        for stage in ("pending", "queued", "running"):
            with self.subTest(stage=stage):
                run_id = self.relay.post_message(self.group_id, "请分派")["relay_run_id"]
                self.accept(lead)
                self.finish(lead, "@执行者 核对内容")
                self.accept(worker)
                if stage == "pending":
                    self.relay.handle_event("core.queue_updated", {
                        "session_id": sid, "queued": [{"id": "external", "sender": "external"}],
                    })
                elif stage == "queued":
                    self.host.sessions[sid]["status"] = "running"
                    self.relay.handle_event("core.session_updated", {"session": self.host.sessions[sid]})
                reply = self.finish(worker, "核对完成")

                if stage == "pending":
                    entry, = self.store.get_run(run_id)["pending_queue"]
                    self.assertTrue(entry["auto_return"])
                    self.assertTrue(self.relay.cancel_queued(self.group_id, entry["id"]))
                    self.relay.handle_event("core.queue_updated", {"session_id": sid, "queued": []})
                elif stage == "queued":
                    _, accepted = self.host.take("core.submit_follow_up")
                    accepted(True, {"outcome": "queued", "queued_id": "return"}, None)
                    turn = self.relay.turns[(self.group["topic_id"], lead["id"])]
                    self.assertTrue(self.relay.cancel_queued(self.group_id, turn.entry_id))
                    cancel, removed = self.host.take("core.remove_queued")
                    self.assertEqual(cancel["queued_id"], "return")
                    removed(True, {"removed": True}, None)
                    self.host.sessions[sid]["status"] = "idle"
                    self.relay.handle_event("core.session_updated", {"session": self.host.sessions[sid]})
                else:
                    self.assertIn("[接力汇回]", self.accept(lead)["prompt"])
                    turn = self.relay.turns[(self.group["topic_id"], lead["id"])]
                    self.relay.stop_member(self.group_id, lead["id"])
                    cancel, _ = self.host.take("core.cancel_request")
                    self.assertEqual(cancel["request_id"], turn.request_id)

                run = self.store.get_run(run_id)
                self.assertEqual((run["status"], run["auto_returns"], run["pending_queue"]), ("completed", 1, []))
                self.assertEqual(reply["id"] in run["lead_delivered"], stage == "running")
                self.assertEqual(self.host.requests, [])
        self.assertEqual(self.watchdog_messages(), [])

    def test_auto_return_includes_replies_before_an_explicit_lead_handoff(self):
        lead = self.member("Lead", lead=True)
        first, middle, last = self.member("甲"), self.member("乙"), self.member("丙")
        run_id = self.relay.post_message(self.group_id, "请分派")["relay_run_id"]
        self.accept(lead)
        self.finish(lead, "@甲 核对构建\n@乙 核对文档\n@丙 核对权限")
        for worker in (first, middle, last):
            self.accept(worker)
        explicit = self.finish(middle, "@Lead 乙的结果已确认")
        prompt = self.accept(lead)["prompt"]
        self.assertIn("乙的结果已确认", prompt)
        self.assertNotIn("[接力汇回]", prompt)
        self.finish(lead, "已收到文档结果")
        earlier = self.finish(first, "甲的构建结果")
        self.assertLess(earlier["id"], explicit["id"])
        self.assertGreaterEqual(self.store.get_member(lead["id"])["last_seen_msg_id"], explicit["id"])
        self.assertEqual(self.host.requests, [])
        latest = self.finish(last, "丙的权限结果")
        prompt = self.accept(lead)["prompt"]
        self.assertIn("[甲] 甲的构建结果", prompt)
        self.assertIn("[丙] 丙的权限结果", prompt)
        self.assertNotIn("乙的结果已确认", prompt)
        delivered = set(self.store.get_run(run_id)["lead_delivered"])
        self.assertTrue(delivered.issuperset({earlier["id"], explicit["id"], latest["id"]}))
        self.finish(lead, "汇总全部结果")
        self.assertEqual(self.store.get_run(run_id)["status"], "completed")
        self.assertEqual(self.host.requests, [])

    def test_explicit_handoff_chain_closes_without_auto_returning_old_delegation(self):
        lead, first, second = self.member("Lead", lead=True), self.member("甲"), self.member("乙")
        run_id = self.relay.post_message(self.group_id, "请分派")["relay_run_id"]
        self.accept(lead)
        self.finish(lead, "@甲 核对构建")
        self.accept(first)
        self.finish(first, "@乙 请接手并直接向 Lead 汇报")
        self.accept(second)
        self.finish(second, "@Lead 构建核对完成")
        prompt = self.accept(lead)["prompt"]
        self.assertIn("构建核对完成", prompt)
        self.assertNotIn("[接力汇回]", prompt)
        self.finish(lead, "已完成汇总，任务结束")

        run = self.store.get_run(run_id)
        self.assertEqual((run["status"], run["auto_returns"], run["return_results"]), ("completed", 0, []))
        self.assertEqual(self.host.requests, [])
        self.assertEqual(self.watchdog_messages(), [])

    def test_handoff_after_mcp_posts_does_not_return_progress_or_confirmation(self):
        for index, (progress, mcp_handoff) in enumerate(((False, True), (True, True), (True, False)), 1):
            with self.subTest(progress=progress, mcp_handoff=mcp_handoff):
                self.group_id = self.store.create_group("接力复验", "workspace")["id"]
                lead = self.member(f"Lead-{index}", lead=True)
                first, second = self.member(f"甲-{index}"), self.member(f"乙-{index}")
                run_id = self.relay.post_message(self.group_id, "请分派")["relay_run_id"]
                self.accept(lead)
                self.finish(lead, f"@甲-{index} 核对构建")
                self.accept(first)

                def post(content):
                    return mcp.call_tool(self.host, {
                        "tool_name": "post_group_message",
                        "caller": first["session_id"],
                        "arguments": {"group_id": self.group_id, "content": content},
                    })["structured_content"]["message"]

                if progress:
                    report = post("阶段同步")
                    self.assertEqual(self.store.get_run(run_id)["return_results"], [report["id"]])
                if mcp_handoff:
                    post(f"@乙-{index} 请接手")
                    self.assertEqual(self.store.get_run(run_id)["return_results"], [])
                    if progress:
                        post("交接后补充说明")
                    self.finish(first, "已转交给乙")
                else:
                    self.finish(first, f"@乙-{index} 请接手")

                self.accept(second)
                self.finish(second, f"@Lead-{index} 构建核对完成")
                prompt = self.accept(lead)["prompt"]
                self.assertIn("构建核对完成", prompt)
                self.assertNotIn("[接力汇回]", prompt)
                self.finish(lead, "已完成汇总，任务结束")
                run = self.store.get_run(run_id)
                self.assertEqual((run["status"], run["auto_returns"], run["return_results"]), ("completed", 0, []))
                self.assertEqual(self.host.requests, [])
                self.assertEqual(self.watchdog_messages(), [])

    def test_auto_return_keeps_terminal_results_next_to_an_explicit_handoff_chain(self):
        lead = self.member("Lead", lead=True)
        first, parallel, successor = self.member("甲"), self.member("乙"), self.member("丙")
        run_id = self.relay.post_message(self.group_id, "请分派")["relay_run_id"]
        self.accept(lead)
        self.finish(lead, "@甲 核对构建\n@乙 核对文档")
        self.accept(first)
        self.accept(parallel)
        self.finish(first, "@丙 请接手构建")
        self.accept(successor)
        terminal = self.finish(parallel, "文档核对完成")
        self.finish(successor, "@Lead 构建核对完成")
        self.assertIn("构建核对完成", self.accept(lead)["prompt"])
        self.assertEqual(self.store.get_run(run_id)["return_results"], [terminal["id"]])
        self.finish(lead, "已收到构建结果")

        prompt = self.accept(lead)["prompt"]
        self.assertIn("[接力汇回]", prompt)
        self.assertIn("[乙] 文档核对完成", prompt)
        self.assertNotIn("构建核对完成", prompt)
        self.finish(lead, "已汇总构建与文档结果")
        run = self.store.get_run(run_id)
        self.assertEqual((run["status"], run["auto_returns"]), ("completed", 1))
        self.assertEqual(self.host.requests, [])
        self.assertEqual(self.watchdog_messages(), [])

    def test_auto_return_remembers_deliveries_across_lead_slots(self):
        self.host.runners = {"runner": {"supports_images": True}}
        lead = self.store.add_member(self.group_id, "Lead", "runner", max_concurrency=2, is_lead=True)
        worker = self.member("执行者")
        for slot in (1, 2):
            instance = self.store.get_or_create_instance(lead["id"], slot)
            self.store.update_instance(instance["id"], session_id=f"lead-{slot}")
            self.host.sessions[f"lead-{slot}"] = {"id": f"lead-{slot}", "status": "idle"}
        post = self.relay.post_message(self.group_id, "@Lead-1 请根据原始截图分派核对", images=[PNG])
        run_id = post["relay_run_id"]
        original = self.accept(lead, slot=1)
        self.finish(lead, "@执行者 核对构建", slot=1)
        self.accept(worker)
        first = self.finish(worker, "第一波构建结果")
        first_return = self.accept(lead, slot=1)
        self.assertIn("第一波构建结果", first_return["prompt"])
        self.assertNotIn("请根据原始截图分派核对", first_return["prompt"])
        self.finish(lead, "@执行者 核对文档", slot=1)
        self.accept(worker)
        self.host.sessions["lead-1"]["status"] = "running"
        second = self.finish(worker, "第二波文档结果")
        switched = self.accept(lead, slot=2)
        prompt = switched["prompt"]
        self.assertIn("第二波文档结果", prompt)
        self.assertNotIn("第一波构建结果", prompt)
        baseline = "[引用 你] @Lead-1 请根据原始截图分派核对"
        self.assertIn(baseline, prompt)
        self.assertLess(prompt.index(baseline), prompt.index("第二波文档结果"))
        self.assertEqual(switched["images"], original["images"])
        self.assertTrue({first["id"], second["id"]} <= set(self.store.get_run(run_id)["lead_delivered"]))
        self.finish(lead, "@执行者 核对权限", slot=2)
        self.accept(worker)
        self.finish(worker, "第三波权限结果")
        repeated_slot = self.accept(lead, slot=2)["prompt"]
        self.assertIn("第三波权限结果", repeated_slot)
        self.assertNotIn("请根据原始截图分派核对", repeated_slot)
        self.assertNotIn("第二波文档结果", repeated_slot)
        self.finish(lead, "三波结果已汇总", slot=2)
        self.assertEqual(self.store.get_run(run_id)["auto_returns"], 3)

    def test_auto_return_excludes_cross_run_steer_and_quote_images_in_either_finish_order(self):
        self.host.runners = {"runner": {"supports_images": True}}
        lead, first, second = self.member("Lead", lead=True), self.member("甲"), self.member("乙")
        for finish_order in ((first, second), (second, first)):
            with self.subTest(last=finish_order[-1]["display_name"]):
                run_id = self.relay.post_message(self.group_id, "请分派")["relay_run_id"]
                self.accept(lead)
                self.finish(lead, "@甲 核对构建\n@乙 核对文档")
                self.accept(first)
                self.accept(second)
                active = self.relay.turns[(self.group["topic_id"], first["id"])]
                self.event(active.session_id, active.request_id, "assistant_delta", text="甲的初步判断")
                first_id = active.message_id
                foreign = self.relay.post_message(
                    self.group_id, "@甲 插话补图", images=[{**PNG, "filename": "插话.png"}], delivery_mode="steer",
                )
                params, accepted = self.host.take("core.submit_follow_up")
                self.assertEqual([image["name"] for image in params["images"]], ["插话.png"])
                self.event(active.session_id, active.request_id, "prompt", sender=params["sender"])
                accepted(True, {"outcome": "steered", "request_id": active.request_id}, None)
                self.assertIn(foreign["id"], active.image_sources)
                own = self.relay.post_message(
                    self.group_id, "本轮标注", "member", second["id"], reply_to_msg_id=foreign["id"],
                    images=[{**PNG, "filename": "本轮.png"}],
                )
                self.assertNotEqual(foreign["relay_run_id"], run_id)
                self.assertEqual(own["relay_run_id"], run_id)
                for worker in finish_order:
                    self.finish(worker, f"{worker['display_name']}的核对结果")
                    if worker == first and worker == finish_order[0]:
                        self.assertEqual(self.store.get_run(run_id)["return_results"],
                                         [own["id"], first_id, active.message_id])
                handoff = self.accept(lead)
                self.assertLess(handoff["prompt"].index("甲的初步判断"), handoff["prompt"].index("插话补图"))
                self.assertLess(handoff["prompt"].index("插话补图"), handoff["prompt"].index("甲的核对结果"))
                self.assertIn("甲的核对结果", handoff["prompt"])
                self.assertIn("乙的核对结果", handoff["prompt"])
                self.assertNotIn("插话.png", handoff["prompt"])
                self.assertEqual(
                    [(image["name"], image["path"]) for image in handoff["images"]],
                    [("本轮.png", own["images"][0]["path"])],
                )
                self.finish(lead, "汇总结束")

    def test_auto_return_does_not_spend_failure_empty_or_timeout_budget(self):
        lead, worker = self.member("Lead", lead=True), self.member("执行者")
        run_id = self.relay.post_message(self.group_id, "请分派")["relay_run_id"]
        self.accept(lead)
        for reason in ("", "失败回执", "回复为空", "模型长时间没有进展", ""):
            self.finish(lead, "@执行者 执行下一项")
            self.accept(worker)
            if reason == "失败回执":
                turn = self.relay.turns[(self.group["topic_id"], worker["id"])]
                self.event(turn.session_id, turn.request_id, "failed", message=reason)
            elif reason == "回复为空":
                self.finish(worker, "")
            elif reason:
                self.host.now += self.host.settings["watchdog_idle_seconds"]
                self.relay.check_watchdog()
                self.assertIn(reason, self.watchdog_messages()[-1]["content"])
                self.assertIn("请 Lead Lead 判断是否继续接力。", self.watchdog_messages()[-1]["content"])
                self.assertIn(reason, self.accept(lead)["prompt"])
                self.finish(lead, "继续等待执行者完成")
                self.finish(worker, "超时后完成")
                self.assertIn("[接力汇回]", self.accept(lead)["prompt"])
                continue
            else:
                self.finish(worker, "任务已完成")
            prompt = self.accept(lead)["prompt"]
            self.assertIn(reason or "[接力汇回]", prompt)
        run = self.store.get_run(run_id)
        self.assertEqual((run["watchdog_wakeups"], run["auto_returns"]), (3, 3))
        self.assertEqual(len(self.watchdog_messages()), 3)

    def test_auto_return_continues_for_25_rounds_without_watchdog(self):
        lead, worker = self.member("Lead", lead=True), self.member("执行者")
        run_id = self.relay.post_message(self.group_id, "请分派")["relay_run_id"]
        self.accept(lead)
        for wave in range(1, 26):
            with self.subTest(wave=wave):
                self.finish(lead, "@执行者 执行下一项")
                self.accept(worker)
                result = f"第 {wave} 轮任务已完成"
                self.finish(worker, result)
                prompt = self.accept(lead)["prompt"]
                self.assertIn("[接力汇回]", prompt)
                self.assertIn(result, prompt)
        self.finish(lead, "25 轮结果已汇总")
        run = self.store.get_run(run_id)
        self.assertEqual((run["status"], run["watchdog_wakeups"], run["auto_returns"]), ("completed", 0, 25))
        self.assertEqual(self.watchdog_messages(), [])
        self.assertEqual(self.host.requests, [])

    def test_auto_return_ignores_direct_user_mentions_plain_broadcasts_and_groups_without_lead(self):
        lead, worker = self.member("Lead", lead=True), self.member("执行者")
        direct_run = self.relay.post_message(self.group_id, "@执行者 核对")["relay_run_id"]
        self.accept(worker)
        self.finish(worker, "核对完成")
        broadcast = self.relay.post_message(self.group_id, "@all 各自汇报")["relay_run_id"]
        self.accept(lead)
        self.finish(lead, "已核对")
        self.accept(worker)
        self.finish(worker, "已复核")
        self.store.update_member(lead["id"], is_lead=False)
        automatic_run = self.relay.post_message(self.group_id, "@Lead 请分派")["relay_run_id"]
        self.accept(lead)
        self.finish(lead, "@执行者 再次核对")
        self.accept(worker)
        self.finish(worker, "再次核对完成")
        for run_id in (direct_run, broadcast, automatic_run):
            run = self.store.get_run(run_id)
            self.assertEqual((run["status"], run["watchdog_wakeups"], run["auto_returns"]), ("completed", 0, 0))
        self.assertEqual(self.watchdog_messages(), [])
        self.assertEqual(self.host.requests, [])
        self.assertEqual(self.host.notices, [])

    def test_group_rules_override_follow_up_and_model_timeout(self):
        worker = self.member("开发")
        self.store.update_group(self.group_id, rules={"watchdog_idle_seconds": 60, "follow_up_mode": "queue"})
        self.relay.post_message(self.group_id, "@开发 开始")
        self.accept(worker)
        self.relay.post_message(self.group_id, "@开发 补充")
        params, accepted = self.host.take("core.submit_follow_up")
        self.assertEqual(params["mode"], "queue")
        accepted(True, {"outcome": "queued", "queued_id": "queued"}, None)
        self.host.now = 59
        self.relay.check_watchdog()
        self.assertEqual(self.watchdog_messages(), [])
        self.host.now = 60
        self.relay.check_watchdog()
        self.assertEqual(len(self.watchdog_messages()), 1)

    def test_watchdog_tracks_snapshots_and_plan_activity(self):
        worker = self.member("执行")
        self.relay.post_message(self.group_id, "@执行 开始")
        self.accept(worker)
        turn = self.relay.turns[(self.group["topic_id"], worker["id"])]
        for call_id, status, count in (
            ("a", "pending", 1), ("a", "in_progress", 1), ("a", "in_progress", 1),
            ("b", "pending", 2), ("b", "failed", 1), ("a", "completed", 0),
            ("a", "completed", 0), ("a", "in_progress", 0), ("c", "completed", 0),
        ):
            self.event(turn.session_id, turn.request_id, "tool_call", tool_name="sh", call_id=call_id, status=status)
            self.assertEqual(turn.running_tools, count)
        self.host.now = 150
        self.event(turn.session_id, turn.request_id, "plan", entries=[])
        self.assertEqual(turn.last_activity_at, 150)
        self.host.now = 749
        self.relay.check_watchdog()
        self.assertEqual(self.watchdog_messages(), [])
        self.host.now = 750
        self.relay.check_watchdog()
        self.assertIn("模型长时间没有进展", self.watchdog_messages()[0]["content"])

    def test_watchdog_heartbeats_match_the_request_and_rearm_after_warning(self):
        worker = self.member("执行")
        self.relay.post_message(self.group_id, "@执行 开始")
        self.accept(worker)
        turn = self.relay.turns[(self.group["topic_id"], worker["id"])]
        ids = {"session_id": turn.session_id, "request_id": turn.request_id}
        self.host.now = 170
        for mismatch in ({"request_id": "old"}, {"session_id": "other"}):
            self.relay.handle_event("core.session_activity", ids | mismatch)
        self.assertEqual(turn.last_activity_at, 0)
        self.relay.handle_event("core.session_activity", ids)
        self.host.now = 769
        self.relay.check_watchdog()
        self.assertFalse(self.watchdog_messages())
        self.host.now = 770
        self.relay.check_watchdog()
        self.assertTrue(turn.stalled_warned)
        self.host.now = 780
        self.relay.handle_event("core.session_activity", ids)
        self.assertFalse(turn.stalled_warned)
        self.assertEqual(turn.last_activity_at, 780)
        self.host.now = 1380
        self.relay.check_watchdog()
        self.assertEqual(len(self.watchdog_messages()), 2)

    def test_mcp_read_only_refreshes_the_calling_runner(self):
        self.assertEqual(self.host.settings["watchdog_idle_seconds"], 600)
        worker = self.member("执行")
        self.relay.post_message(self.group_id, "@执行 开始")
        self.accept(worker)
        turn = self.relay.turns[(self.group["topic_id"], worker["id"])]
        args = {"tool_name": "read_group_messages", "caller": turn.session_id,
                "arguments": {"group_id": self.group_id}}
        self.host.now = 590
        mcp.call_tool(self.host, args | {"caller_target": "bots"})
        self.assertEqual(turn.last_activity_at, 0)
        mcp.call_tool(self.host, args | {"caller_target": "runners"})
        self.assertEqual(turn.last_activity_at, 590)
        self.host.now = 600
        self.relay.check_watchdog()
        self.assertFalse(self.watchdog_messages())

    def test_watchdog_default_tool_timeout_shows_only_a_running_tool(self):
        self.assertEqual(self.host.settings["watchdog_idle_seconds"], 600)
        self.assertEqual(self.host.settings["watchdog_tool_seconds"], 1800)
        worker = self.member("执行")
        self.relay.post_message(self.group_id, "@执行 开始")
        self.accept(worker)
        turn = self.relay.turns[(self.group["topic_id"], worker["id"])]
        for name, status in [("build", "in_progress"), ("read", "in_progress"), ("read", "completed")]:
            self.event(turn.session_id, turn.request_id, "tool_call", tool_name=name, call_id=name, status=status)
        self.host.now = 1799
        self.relay.check_watchdog()
        self.assertFalse(self.watchdog_messages())
        self.host.now = 1800
        self.relay.check_watchdog()
        reason = self.watchdog_messages()[0]["content"]
        self.assertIn("工具长时间没有进展（build）", reason)
        self.assertNotIn("read", reason)

    def test_watchdog_uses_two_thresholds_and_rearms_after_activity(self):
        self.store.update_group(self.group_id, rules={"watchdog_tool_seconds": 1200})
        model, tool = self.member("模型"), self.member("工具")
        self.relay.post_message(self.group_id, "@模型 开始")
        self.relay.post_message(self.group_id, "@工具 开始")
        self.accept(model)
        self.accept(tool)
        model_turn = self.relay.turns[(self.group["topic_id"], model["id"])]
        tool_turn = self.relay.turns[(self.group["topic_id"], tool["id"])]
        self.event(tool_turn.session_id, tool_turn.request_id, "tool_call", tool_name="build", ok=None)
        for when, warnings in ((599, 0), (600, 1), (1199, 1), (1200, 2)):
            self.host.now = when
            self.relay.check_watchdog()
            self.assertEqual(len(self.watchdog_messages()), warnings)
        self.assertEqual(tool_turn.running_tools, 1)
        self.assertIn("模型长时间没有进展", self.watchdog_messages()[0]["content"])
        self.assertIn("工具长时间没有进展", self.watchdog_messages()[1]["content"])
        self.host.now = 1210
        self.event(tool_turn.session_id, tool_turn.request_id, "tool_call", tool_name="build", ok=True)
        self.event(tool_turn.session_id, tool_turn.request_id, "tool_call", tool_name="build", ok=False)
        self.assertEqual(tool_turn.running_tools, 0)
        self.host.now = 1280
        self.event(model_turn.session_id, model_turn.request_id, "thought_delta", text="开始检查")
        self.host.now = 1340
        self.relay.handle_event("core.usage_updated", {"session_id": model_turn.session_id, "usage": {}})
        self.host.now = 1810
        self.relay.check_watchdog()
        self.assertEqual(len(self.watchdog_messages()), 3)
        self.host.now = 1940
        self.relay.check_watchdog()
        self.assertEqual(len(self.watchdog_messages()), 4)
        self.assertEqual(self.host.requests, [])

    def test_watchdog_pauses_for_overlapping_approval_and_question(self):
        lead, worker = self.member("Lead", lead=True), self.member("执行者")
        self.relay.post_message(self.group_id, "@all 依次汇报")
        self.accept(lead)
        self.finish(lead, "请开始")
        self.accept(worker)
        turn = self.relay.turns[(self.group["topic_id"], worker["id"])]
        self.host.now = 100
        self.relay.handle_event("core.approval_updated", {
            "session_id": turn.session_id, "approval": {"approval_id": "a", "request_id": turn.request_id},
        })
        self.host.now = 450
        self.relay.handle_event("core.question_updated", {
            "session_id": turn.session_id, "question": {"question_id": "q", "request_id": turn.request_id},
        })
        self.relay.handle_event("core.approval_updated", {"session_id": turn.session_id, "approval": None})
        self.relay.check_watchdog()
        self.assertEqual(self.watchdog_messages(), [])
        self.host.now = 500
        self.relay.handle_event("core.question_updated", {"session_id": turn.session_id, "question": None})
        self.host.now = 999
        self.relay.check_watchdog()
        self.assertEqual(self.watchdog_messages(), [])
        self.host.now = 1000
        self.relay.check_watchdog()
        self.assertEqual(len(self.watchdog_messages()), 1)
        self.assertIn("模型长时间没有进展", self.accept(lead)["prompt"])
        self.assertEqual(self.store.get_message(turn.message_id)["status"], "streaming")

    def test_native_steer_omits_equal_options_and_keeps_same_stream(self):
        worker = self.member("开发")
        sid = worker["session_id"]
        self.host.runners["runner"] = {"thinking_levels": ["high"]}
        self.store.update_member(worker["id"], thinking_level="high", service_tier="priority")
        self.host.sessions[sid].update(thinking_level="high", service_tier="priority")
        self.relay.post_message(self.group_id, "@开发 开始")
        self.accept(worker)
        turn = self.relay.turns[(self.group["topic_id"], worker["id"])]
        self.event(sid, turn.request_id, "assistant_delta", text="正在检查")
        post = self.relay.post_message(self.group_id, "@开发 补充一个条件")
        params, accepted = self.host.take("core.submit_follow_up")
        self.assertEqual(params["mode"], "steer")
        self.assertNotIn("thinking_level", params)
        self.assertNotIn("service_tier", params)
        self.event(sid, turn.request_id, "prompt", sender=params["sender"])
        accepted(True, {"outcome": "steered", "request_id": turn.request_id}, None)
        self.assertIs(self.relay.turns[(self.group["topic_id"], worker["id"])], turn)
        self.assertEqual(post["dispatches"], [{"target": "开发", "delivery": "steered", "queued_count": 0}])
        self.assertEqual(self.store.get_run(post["relay_run_id"])["status"], "completed")
        reply = self.finish(worker, "补充条件已纳入")
        _, first, steer, last = self.store.list_messages(self.group_id)
        self.assertEqual(reply, last)
        self.assertEqual((first["content"], first["status"], first["steer_continued"]), ("正在检查", "completed", 1))
        self.assertEqual((last["content"], last["reply_to_msg_id"]), ("补充条件已纳入", steer["id"]))
        self.assertEqual((first["turn_segment"], last["turn_segment"]), (0, 1))
        self.assertEqual(last["steered_from_msg_id"], first["id"])
        self.assertEqual(last["request_id"], first["request_id"])
        self.assertEqual(self.watchdog_messages(), [])

    def test_console_then_group_steers_count_empty_and_process_only_segments(self):
        worker = self.member("开发")
        self.relay.post_message(self.group_id, "@开发 开始")
        initial = self.accept(worker)
        turn, = self.relay.turns.values()
        sid, rid = turn.session_id, turn.request_id
        self.event(sid, rid, "prompt", sender=initial["sender"])
        self.event(sid, rid, "thought_delta", text="  ")
        self.event(sid, rid, "assistant_delta", text="\n")
        self.event(sid, rid, "plan", entries=[])
        self.event(sid, rid, "prompt", sender="local")
        self.assertTrue(turn.has_steered_segments)
        for index in range(2):
            self.relay.post_message(self.group_id, f"@开发 调整{index}", delivery_mode="steer")
            params, accepted = self.host.take("core.submit_follow_up")
            accepted(True, {"outcome": "steered", "request_id": rid}, None)
            if index:
                self.event(sid, rid, "thought_delta", text="思考")
            self.event(sid, rid, "prompt", sender=params["sender"])
        self.assertEqual(turn.segment_index, 3)
        self.assertFalse(turn.segment_has_visible_output)
        self.event(sid, rid, "tool_call", tool_name="搜索")
        self.event(sid, rid, "prompt", sender="local")
        self.event(sid, rid, "plan", entries=[{"content": "检查"}])
        self.event(sid, rid, "prompt", sender="local")
        self.finish(worker, "最终结果")
        rows = [self.store.get_message(i) for i in turn.segment_message_ids]
        self.assertEqual([row["turn_segment"] for row in rows], list(range(6)))
        self.assertEqual([row["hidden"] for row in rows], [1, 1, 0, 0, 0, 0])
        self.assertEqual([row["turn_segment"] for row in self.store.list_messages(
            self.group_id, sender_name="开发")], [2, 3, 4, 5])
        self.assertEqual(self.watchdog_messages(), [])

    def test_only_last_segment_supplies_directed_dispatch_offsets_and_trigger(self):
        lead = self.member("规划", lead=True)
        worker = self.store.add_member(self.group_id, "开发", "runner", max_concurrency=2)
        for slot in (1, 2):
            instance = self.store.get_or_create_instance(worker["id"], slot)
            sid = f"开发-{slot}"
            self.store.update_instance(instance["id"], session_id=sid)
            self.host.sessions[sid] = {"id": sid, "status": "idle"}
        self.relay.post_message(self.group_id, "请安排")
        self.accept(lead)
        turn, = self.relay.turns.values()
        self.event(turn.session_id, turn.request_id, "assistant_delta", text="@开发-1 废弃任务")
        self.event(turn.session_id, turn.request_id, "prompt", sender="local")
        last = self.finish(lead, "调整后的安排\n@开发-2 新任务")
        self.assertEqual(last["mentions"], ["开发-2"])
        prompt = self.accept(worker, 2)["prompt"]
        self.assertIn("新任务", prompt)
        self.assertNotIn("废弃任务", prompt)
        child, = self.relay.turns.values()
        reply = self.store.get_message(child.message_id)
        self.assertEqual(reply["reply_to_msg_id"], last["id"])
        self.assertEqual(reply["directed_start"], last["content"].index("@开发-2"))

    def test_steer_voids_old_dispatch_and_lead_notifies_once_even_with_empty_tail(self):
        lead = self.member("规划", lead=True)
        self.member("开发")
        for tail in ("", "暂缓执行"):
            self.relay.post_message(self.group_id, "请安排")
            self.accept(lead)
            turn, = self.relay.turns.values()
            with patch.object(self.host, "on_lead_message") as notify:
                self.event(turn.session_id, turn.request_id, "assistant_delta", text="@开发 开始")
                self.event(turn.session_id, turn.request_id, "prompt", sender="local")
                notify.assert_not_called()
                self.assertEqual(self.host.requests, [])
                last = self.finish(lead, tail)
                notify.assert_called_once()
                self.assertEqual(notify.call_args.args[2]["content"], tail or "@开发 开始")
                self.assertEqual(last["mentions"], [])
                self.assertEqual(self.host.requests, [])

    def test_partial_segments_do_not_return_before_success_or_after_failure(self):
        for status in ("cancelled", "failed"):
            worker = self.member(status)
            post = self.relay.post_message(self.group_id, f"@{status} 执行")
            self.accept(worker)
            turn, = self.relay.turns.values()
            old_id = turn.message_id
            self.event(turn.session_id, turn.request_id, "assistant_delta", text="未确认的成果")
            self.event(turn.session_id, turn.request_id, "prompt", sender="local")
            for phase in ("streaming", status):
                if phase == status:
                    self.event(turn.session_id, turn.request_id, status, message="中断")
                run = self.store.get_run(post["relay_run_id"])
                self.assertEqual(run["return_results"], [])
                self.assertNotIn(old_id, [row["id"] for row in self.store.unread_run_messages(run, "lead")])
                self.assertEqual(self.store.get_message(old_id)["status"], "completed")
                self.assertEqual(self.store.get_message(turn.message_id)["status"], phase)

    def test_parallel_slot_return_includes_steer_text_in_order_without_foreign_images(self):
        self.host.runners = {"runner": {"supports_images": True}}
        lead = self.member("规划", lead=True)
        worker = self.store.add_member(self.group_id, "开发", "runner", max_concurrency=2)
        for sid in ("1", "2"):
            slot = self.store.get_or_create_instance(worker["id"], int(sid))
            self.store.update_instance(slot["id"], session_id=sid)
            self.host.sessions[sid] = {"id": sid, "status": "idle"}
        run_id = self.relay.post_message(self.group_id, "请安排")["relay_run_id"]
        self.accept(lead)
        self.finish(lead, "@开发-1 任务甲\n@开发-2 任务乙")
        self.accept(worker, 1)
        self.accept(worker, 2)
        turn = next(t for t in self.relay.turns.values() if t.instance_slot == 1)
        old_id = turn.message_id
        self.event("1", turn.request_id, "assistant_delta", text="初步结论")
        steer_ids = []
        for text in ("补充限制", "再次调整"):
            post = self.relay.post_message(self.group_id, f"@开发-1 {text}", images=[PNG], delivery_mode="steer")
            steer_ids.append(post["id"])
            params, accepted = self.host.take("core.submit_follow_up")
            accepted(True, {"outcome": "steered", "request_id": turn.request_id}, None)
            self.event("1", turn.request_id, "prompt", sender=params["sender"])
        self.finish(worker, "", 1)
        self.assertEqual(self.watchdog_messages(), [])
        self.assertEqual(self.store.get_run(run_id)["return_results"], [old_id])
        self.assertEqual(self.host.requests, [])
        self.finish(worker, "乙已完成", 2)
        handoff = self.accept(lead)
        self.assertNotIn("images", handoff)
        prompt = handoff["prompt"]
        self.assertLess(prompt.index("初步结论"), prompt.index("补充限制"))
        self.assertLess(prompt.index("补充限制"), prompt.index("再次调整"))
        self.assertIn("乙已完成", prompt)
        run = self.store.get_run(run_id)
        self.assertTrue(set(steer_ids).issubset(run["lead_delivered"]))
        self.assertEqual(self.store.unread_run_messages(run, lead["id"]), [])

    def test_steer_compares_against_a_queued_turns_effective_overrides(self):
        worker = self.member("开发")
        sid = worker["session_id"]
        self.host.runners["runner"] = {
            "thinking_levels": ["medium", "high"], "service_tiers": SPEED_TIERS,
            "default_service_tier": "default",
        }
        self.host.sessions[sid].update(status="running", thinking_level="high", service_tier="default")
        self.store.update_member(worker["id"], thinking_level="high", service_tier="priority")
        self.relay.post_message(self.group_id, "@开发[medium] 当前任务", delivery_mode="queue")
        queued, accepted = self.host.take("core.submit_follow_up")
        accepted(True, {"outcome": "queued", "queued_id": "q-active"}, None)
        self.event(sid, "q-active", "prompt", sender=queued["sender"])
        active = self.relay.turns[(self.group["topic_id"], worker["id"])]
        self.assertEqual((active.effective_thinking_level, active.effective_service_tier), ("medium", "priority"))
        self.assertEqual(self.host.sessions[sid]["thinking_level"], "high")
        self.assertEqual(self.host.sessions[sid]["service_tier"], "default")

        self.relay.post_message(self.group_id, "@开发[medium] 补充", delivery_mode="steer")
        steer, accepted = self.host.take("core.submit_follow_up")
        self.assertNotIn("thinking_level", steer)
        self.assertNotIn("service_tier", steer)
        accepted(True, {"outcome": "steered", "request_id": "q-active"}, None)
        self.event(sid, "q-active", "prompt", sender=steer["sender"])
        self.assertEqual(self.relay._queued_option_writeback[sid], {"thinking_level": "medium", "service_tier": "priority"})

        self.store.update_member(worker["id"], service_tier="default")
        self.relay.post_message(self.group_id, "@开发[high] 切换设置", delivery_mode="steer")
        changed, accepted = self.host.take("core.submit_follow_up")
        self.assertEqual((changed["mode"], changed["thinking_level"], changed["service_tier"]),
                         ("steer", "high", "default"))
        accepted(True, {"outcome": "queued", "queued_id": "q-next"}, None)
        self.event(sid, "q-active", "assistant_delta", text="已完成")
        self.event(sid, "q-active", "completed")
        self.event(sid, "q-next", "prompt", sender=changed["sender"])
        next_turn = self.relay.turns[(self.group["topic_id"], worker["id"])]
        self.assertEqual((next_turn.effective_thinking_level, next_turn.effective_service_tier), ("high", "default"))
        self.assertNotIn(sid, self.relay._queued_option_writeback)

    def test_restarted_steer_keeps_inherited_queue_options_for_the_next_steer(self):
        worker = self.member("执行者")
        sid = worker["session_id"]
        self.host.runners["runner"] = {
            "thinking_levels": ["medium", "high"], "service_tiers": SPEED_TIERS,
            "default_service_tier": "default",
        }
        snapshot = self.host.sessions[sid]
        snapshot.update(status="running", thinking_level="high", service_tier="default")
        self.store.update_member(worker["id"], thinking_level="high", service_tier="priority")
        self.relay.post_message(self.group_id, "@执行者[medium] 开始", delivery_mode="queue")
        first, accepted = self.host.take("core.submit_follow_up")
        accepted(True, {"outcome": "queued", "queued_id": "initial"}, None)
        self.event(sid, "initial", "prompt", sender=first["sender"])

        previous_id = "initial"
        for next_id in ("first-steer", "second-steer"):
            self.relay.post_message(self.group_id, "@执行者[medium] 调整方向", delivery_mode="steer")
            submitted, accepted = self.host.take("core.submit_follow_up")
            self.assertEqual(submitted["mode"], "steer")
            self.assertNotIn("thinking_level", submitted)
            self.assertNotIn("service_tier", submitted)
            accepted(True, {"outcome": "steered", "request_id": previous_id}, None)
            item = {"id": next_id, "sender": submitted["sender"], "thinking_level": "medium", "service_tier": "priority"}
            self.relay.handle_event("core.queue_updated", {"session_id": sid, "queued": [item]})
            queued, = self.relay.host_queues[sid]
            waiting = self.relay.follow_ups[submitted["sender"]]
            self.assertEqual((queued["thinking_level"], queued["service_tier"]), ("medium", "priority"))
            self.assertEqual(waiting.request_options, {"thinking_level": "medium", "service_tier": "priority"})
            self.event(sid, previous_id, "cancelled")
            self.event(sid, next_id, "prompt", sender=submitted["sender"])
            self.relay.handle_event("core.session_updated", {"session": snapshot})
            active = self.relay.turns[(self.group["topic_id"], worker["id"])]
            self.assertEqual((active.effective_thinking_level, active.effective_service_tier), ("medium", "priority"))
            previous_id = next_id

    def test_watchdog_rearms_after_previously_warned_turn_leaves_control(self):
        worker = self.member("执行者")
        self.relay.post_message(self.group_id, "@执行者 检查")
        self.accept(worker)
        sid = worker["session_id"]
        self.host.now = 600
        self.relay.check_watchdog()
        turn = self.relay.turns[(self.group["topic_id"], worker["id"])]
        self.assertTrue(turn.stalled_warned)
        self.relay.handle_event("core.approval_updated", {
            "session_id": sid, "approval": {"approval_id": "approve", "request_id": turn.request_id},
        })
        self.host.now = 2000
        self.relay.check_watchdog()
        self.assertEqual(len(self.watchdog_messages()), 1)
        self.relay.handle_event("core.approval_updated", {"session_id": sid, "approval": None})
        self.assertFalse(turn.stalled_warned)
        self.relay.check_watchdog()
        self.host.now += 599
        self.relay.check_watchdog()
        self.assertEqual(len(self.watchdog_messages()), 1)
        self.host.now += 1
        self.relay.check_watchdog()
        self.assertEqual(len(self.watchdog_messages()), 2)

    def test_mcp_member_posts_count_as_reply_and_keep_merged_steer_mode(self):
        lead, worker, next_member = self.member("Lead", lead=True), self.member("执行者"), self.member("核对")
        intro = self.relay.post_message(self.group_id, "@all 开始")
        self.accept(lead)
        self.finish(lead, "@执行者 检查")
        self.accept(worker)
        self.relay.post_message(self.group_id, "已核实，@核对 再检查", sender_type="member",
                                sender_id=worker["id"], delivery_mode="steer")
        run = self.store.get_run(intro["relay_run_id"])
        self.assertEqual([(item["member_id"], item["delivery_mode"]) for item in run["pending_queue"]],
                         [(next_member["id"], "steer")])
        active = self.relay.turns[(self.group["topic_id"], worker["id"])]
        self.event(active.session_id, active.request_id, "completed")
        self.accept(next_member)
        self.relay.post_message(self.group_id, "群内汇报已完成", sender_type="member", sender_id=next_member["id"])
        active = self.relay.turns[(self.group["topic_id"], next_member["id"])]
        self.event(active.session_id, active.request_id, "completed")
        prompt = self.accept(lead)["prompt"]
        self.assertIn("[接力汇回]", prompt)
        self.assertIn("[核对] 群内汇报已完成", prompt)
        self.finish(lead, "汇总完成")
        self.assertEqual(self.watchdog_messages(), [])
        self.assertEqual(self.store.get_run(intro["relay_run_id"])["status"], "completed")

    def test_interrupt_steer_uses_new_request_even_before_rpc_result(self):
        self.member("Lead", lead=True)
        worker = self.member("开发")
        sid = worker["session_id"]
        self.relay.post_message(self.group_id, "@开发 旧任务")
        self.accept(worker)
        old = self.relay.turns[(self.group["topic_id"], worker["id"])]
        self.event(sid, old.request_id, "assistant_delta", text="旧输出")
        post = self.relay.post_message(self.group_id, "@开发 改成新任务", delivery_mode="steer")
        params, accepted = self.host.take("core.submit_follow_up")
        self.relay.handle_event("core.queue_updated", {
            "session_id": sid, "queued": [{"id": "new", "sender": params["sender"]}],
        })
        self.event(sid, old.request_id, "cancelled")
        self.assertFalse(self.relay.queued_for_member(self.group_id, worker["id"])[0]["paused"])
        self.event(sid, "new", "prompt", sender=params["sender"])
        self.relay.handle_event("core.queue_updated", {"session_id": sid, "queued": []})
        self.assertEqual(post["dispatches"][0]["delivery"], "started")
        new = self.relay.turns[(self.group["topic_id"], worker["id"])]
        self.assertEqual(new.request_id, "new")
        reply = self.finish(worker, "新输出")
        accepted(True, {"outcome": "steered", "request_id": old.request_id}, None)
        self.assertEqual(post["dispatches"][0]["delivery"], "started")
        self.assertEqual(reply["reply_to_msg_id"], post["id"])
        old_reply = self.store.get_message(old.message_id)
        self.assertEqual((old_reply["status"], old_reply["tool_hint"], old_reply["content"]),
                         ("cancelled", "已插话打断", "旧输出"))
        self.assertEqual(self.watchdog_messages(), [])
        self.assertEqual(self.host.requests, [])

    def test_dispatch_timeout_cancels_late_rpc_or_prompt_without_restoring_turn(self):
        for case in ("send_reply", "send_event", "queue_reply", "steer_reply", "steer_event", "steer_new_event"):
            with self.subTest(case=case):
                worker = self.member(case)
                sid = worker["session_id"]
                method = "core.send_prompt" if case.startswith("send_") else "core.submit_follow_up"
                if method == "core.submit_follow_up":
                    self.host.sessions[sid]["status"] = "running"
                replies = []
                self.relay.post_message(
                    self.group_id, f"@{case} 超时测试",
                    delivery_mode="steer" if case.startswith("steer_") else "queue", on_dispatched=replies.append,
                )
                params, accepted = self.host.take(method)
                turn = self.relay.turns[(self.group["topic_id"], worker["id"])]
                self.host.now += 20
                self.relay.expire_dispatches(self.host.now)
                self.assertNotIn((self.group["topic_id"], worker["id"]), self.relay.turns)
                self.assertEqual(replies[0]["dispatches"][0]["delivery"], "failed")
                self.assertEqual(self.store.get_message(turn.message_id)["status"], "failed")

                if case == "send_event":
                    self.event(sid, "late-request", "prompt", sender=params["sender"])
                if case.startswith("send_"):
                    accepted(True, {"request_id": "late-request"}, None)
                    cancelled, _ = self.host.take("core.cancel_request")
                    self.assertEqual(cancelled, {"request_id": "late-request"})
                    self.event(sid, "late-request", "prompt", sender=params["sender"])
                elif case == "steer_event":
                    accepted(True, {"outcome": "steered", "request_id": "old-request"}, None)
                    self.assertEqual(self.host.requests, [])
                    self.event(sid, "old-request", "prompt", sender=params["sender"])
                elif case == "steer_new_event":
                    self.event(sid, "new-request", "prompt", sender=params["sender"])
                    self.assertEqual(self.host.requests, [])
                    accepted(True, {"outcome": "steered", "request_id": "old-request"}, None)
                    cancelled, _ = self.host.take("core.cancel_request")
                    self.assertEqual(cancelled, {"request_id": "new-request"})
                else:
                    if case == "queue_reply":
                        accepted(True, {"outcome": "queued", "queued_id": "late-queue"}, None)
                    else:
                        accepted(True, {"outcome": "steered", "request_id": "old-request"}, None)
                        self.assertEqual(self.host.requests, [])
                        self.relay.handle_event("core.queue_updated", {
                            "session_id": sid, "queued": [{"id": "late-queue", "sender": params["sender"]}],
                        })
                    removed, confirmed = self.host.take("core.remove_queued")
                    self.assertEqual(removed, {"session_id": sid, "queued_id": "late-queue"})
                    confirmed(True, {"removed": True}, None)
                self.assertEqual(self.host.requests, [])
                self.assertEqual(len(replies), 1)
                self.assertNotIn((self.group["topic_id"], worker["id"]), self.relay.turns)
                self.assertEqual(self.store.get_message(turn.message_id)["status"], "failed")

    def test_late_native_steer_does_not_cancel_the_original_group_turn(self):
        worker = self.member("执行者")
        sid = worker["session_id"]
        self.relay.post_message(self.group_id, "@执行者 开始")
        self.accept(worker)
        original = self.relay.turns[(self.group["topic_id"], worker["id"])]
        replies = []
        self.relay.post_message(self.group_id, "@执行者 追加", delivery_mode="steer", on_dispatched=replies.append)
        params, accepted = self.host.take("core.submit_follow_up")

        self.host.now += 20
        self.relay.expire_dispatches(self.host.now)
        self.assertEqual(replies[0]["dispatches"][0]["delivery"], "failed")
        self.event(sid, original.request_id, "prompt", sender=params["sender"])
        accepted(True, {"outcome": "steered", "request_id": original.request_id}, None)
        self.assertEqual(self.host.requests, [])
        self.assertIs(self.relay.turns[(self.group["topic_id"], worker["id"])], original)
        self.assertEqual(original.segment_index, 1)
        self.assertTrue(self.store.get_message(original.segment_message_ids[0])["hidden"])
        self.assertEqual(self.finish(worker, "原轮继续输出")["content"], "原轮继续输出")
        self.assertEqual(len(replies), 1)

    def test_cancelling_local_queue_keeps_the_running_slot_and_other_runs(self):
        first, second = self.member("甲"), self.member("乙")
        self.relay.post_message(self.group_id, "@甲 开始")
        serial = self.relay.post_message(self.group_id, "@all 依次检查")
        queued_id = serial["dispatches"][0]["queued_id"]
        self.assertTrue(self.relay.cancel_queued(self.group_id, queued_id))
        self.assertFalse(self.relay.cancel_queued(self.group_id, queued_id))
        self.accept(first)
        self.accept(second)
        self.assertEqual({turn.member_id for turn in self.relay.turns.values()}, {first["id"], second["id"]})



def walk_ui(node):
    yield node
    for child in node.get("children", ()):
        yield from walk_ui(child)
    if node["kind"] == "button":
        for item in node.get("menu_items", ()):
            yield {"kind": "menu_item", **item}
    elif node["kind"] == "chat_composer":
        for child in (*node["leading_actions"], *node["trailing_actions"]):
            yield from walk_ui(child)
        for control in node.get("controls", ()):
            for child in control.get("extra_actions", ()):
                yield from walk_ui(child)
        if node.get("footer"):
            yield from walk_ui(node["footer"])
    elif node["kind"] == "chat_message":
        for block in node["blocks"]:
            yield block
            if block["kind"] == "custom":
                yield from walk_ui(block["node"])
        for child in (*node.get("actions", ()), *node.get("tags", ())):
            yield from walk_ui(child)

    elif node["kind"] == "chat_timeline":
        for child in (*node["header"], *node["items"], *node["footer"]):
            yield from walk_ui(child)
        if node.get("empty_state"):
            yield from walk_ui(node["empty_state"])


def find_ui(root, **attributes):
    return next(
        node for node in walk_ui(root)
        if all(node.get(key) == value for key, value in attributes.items())
    )


class ProtocolTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.output = io.StringIO()
        self.now = 100.0
        self.plugin = AgentGroupPlugin(self.output, lambda: self.now)
        self.initial_frame = {"event": "host.init", "params": {
            "protocol_version": 3, "data_dir": self.directory.name,
            "settings": {"context_warn_percent": 70.0},
            "app": {"active_view": "plugin:agent-group"},
            "snapshot": {
                "sessions": [],
                "workspaces": [{"id": "ws", "name": "工作区"}],
                "runners": [{"id": "runner", "display_name": "执行器", "available": True,
                             "detected_models": ["model"], "thinking_levels": ["high"],
                             "service_tiers": SPEED_TIERS, "default_service_tier": "default"}],
            },
        }}
        self.plugin.handle_frame(self.initial_frame)
        self.slot_visible("right_panel", True)
        self.addCleanup(self.plugin.store.close)
        initialization = self.frames()
        self.initial_routes, = [f for f in initialization if f.get("method") == "ui.set_session_notifications"]
        self.initial_context, = [f["params"] for f in initialization if f.get("method") == "app.set_view_context"]
        self.reply(next(frame for frame in initialization if frame["method"] == "bots.list"),
                   {"bots": [{"id": "bot", "display_name": "Bot"}]})
        startup_frames = self.frames()
        self.assertEqual(
            [tool["name"] for tool in startup_frames[0]["params"]["tools"]],
            [
                "list_groups", "list_runners", "update_member", "get_group",
                "read_group_messages", "search_group_messages",
                "post_group_message", "start_new_topic", "stop_group_relay", "stop_member", "reset_member",
                "list_topics", "create_topic", "archive_topic", "reopen_topic",
                "list_pending_controls", "respond_approval", "answer_question", "create_group", "update_group",
                "add_member", "remove_member", "rename_topic", "mark_topic_read",
                "request_user_decision", "resolve_user_decision", "list_pending_decisions",
            ],
        )
        self.assertEqual(
            [event["name"] for event in startup_frames[1]["params"]["events"]],
            ["control_required", "decision_required"],
        )

    def frames(self, *, include_title_config=False):
        lines = self.output.getvalue().splitlines()
        self.output.seek(0)
        self.output.truncate()
        frames = []
        for line in lines:
            frame = json.loads(line)
            if not include_title_config and frame.get("method") == "core.get_title_generation_config":
                self.reply(frame, {"enabled": False})
            else:
                frames.append(frame)
        return frames

    def expect_notification_sync(self):
        request, = self.frames()
        self.assertEqual(request["method"], "ui.set_session_notifications")
        self.reply(request, {"ok": True})
        return request["params"]["items"]

    def title_config_request(self):
        request, = [f for f in self.frames(include_title_config=True)
                    if f.get("method") == "core.get_title_generation_config"]
        return request

    def reply(self, request, result):
        self.plugin.handle_frame({"id": request["id"], "ok": True, "result": result})

    def action(self, action_id, *, slot="main_view", **payload):
        self.plugin.handle_frame({"event": "ui.action", "params": {
            "action_id": action_id, "source": "slot", "slot": slot, "payload": payload,
        }})

    def slot_visible(self, slot, visible):
        self.plugin.handle_frame({"event": "ui.slot_state", "params": {"slot": slot, "visible": visible}})

    def click(self, root, action_id, *, slot="main_view", **payload):
        node = find_ui(root, action_id=action_id)
        self.assertFalse(node.get("disabled"))
        self.action(action_id, slot=slot, **{**node.get("payload", {}), **payload})

    def tab_action(self, header, action, topic_id=None):
        strip = find_ui(header, kind="tab_strip", key="topic-tabs")
        if action == "add":
            payload = strip["add_payload"]
        else:
            item = next(item for item in strip["items"] if item["id"] == (topic_id or strip["active_id"]))
            payload = {**item["payload"], "id": item["id"]}
        self.action(strip[f"{action}_action_id"], slot="main_header", **payload)

    def open_history(self):
        self.render()
        self.switch_tab("history")
        return self.render()["command_tab"]

    def switch_tab(self, section):
        self.slot_visible("command_tab", True)
        self.action("switch_tab", slot="command_tab", value=section)

    def pick_model(self, form, runner_id, *, model=None, thinking_level=None, service_tier=None, slot="command_tab"):
        self.click(form, "mf_model_picker", slot=slot, runner_id=runner_id, model=model,
                   thinking_level=thinking_level, service_tier=service_tier)

    def render(self):
        self.plugin.flush_render()
        roots = {}
        for frame in self.frames():
            if frame.get("method") == "ui.render":
                roots[frame["params"]["slot"]] = frame["params"]["root"]
                self.reply(frame, {})
            elif frame.get("method") == "ui.set_badge":
                self.reply(frame, {})
        return roots

    def surface(self, entry, mode, visible=True):
        self.plugin.handle_frame({"event": "ui.surface_changed", "params": {
            "entry_id": entry, "mode": mode, "visible": visible,
        }})

    def open_roster(self):
        self.slot_visible("popover", True)
        return self.render()["popover"]

    def test_remote_slots_keep_rendering_when_desktop_leaves(self):
        self.slot_visible("main_view", True)
        self.slot_visible("main_header", True)
        self.render()
        self.plugin.handle_frame({"event": "app.changed", "params": {"app": {"active_view": "command"}}})
        group = self.plugin.store.create_group("远程协作", "ws")
        self.plugin.select_group(group["id"])
        roots = self.render()
        self.assertIn("main_view", roots)
        self.assertIn("main_header", roots)
        self.slot_visible("main_header", False)
        self.plugin.group_changed()
        roots = self.render()
        self.assertIn("main_view", roots)
        self.assertNotIn("main_header", roots)
        self.slot_visible("main_view", False)
        self.plugin.group_changed()
        self.assertNotIn("main_view", self.render())

    def test_header_tools_and_local_surfaces_are_hidden_outside_group_view(self):
        manifest = tomllib.loads((Path(__file__).resolve().parents[1] / "plugin.toml").read_text())
        self.assertIn("header_tools", manifest["slots"])
        actions = manifest["entries"]["header_actions"]
        action, = actions
        self.assertEqual(action["id"], "view_options")
        self.assertEqual(action["mode"], "popover")
        self.assertEqual(action["scope"], "view_local")
        self.assertEqual(action["surfaces"], ["card", "panel", "tab"])
        self.assertNotIn("fullscreen_mode", action)
        self.assertFalse(manifest["panel_header"])
        self.assertFalse(manifest["popover_header"])
        self.assertEqual(manifest["slots"], ["left_sidebar", "main_view", "main_header", "header_tools",
                                             "right_panel", "command_tab", "popover"])
        self.slot_visible("header_tools", True)
        self.plugin.select_group(self.plugin.store.create_group("切换", "ws")["id"])
        roots = self.render()
        self.assertEqual([child["kind"] for child in roots["main_header"]["children"]], ["tab_strip"])
        self.assertEqual(sum(n["kind"] == "context_actions" for n in walk_ui(roots["header_tools"])), 1)
        self.slot_visible("header_tools", False)
        self.plugin.handle_frame({"event": "app.changed", "params": {"app": {"active_view": "command"}}})
        self.plugin.group_changed()
        self.assertNotIn("header_tools", self.render())
        self.slot_visible("header_tools", True)
        self.assertIn("header_tools", self.render())

    def test_avatar_edit_while_running_keeps_identity_draft_streaming_and_mcp_isolated(self):
        store = self.plugin.store
        gid = store.create_group("开发群", "ws")["id"]
        mid = store.add_member(gid, "开发", "runner", role_prompt="实现功能", model="model", thinking_level="high")["id"]
        store.update_member(mid, session_id="running")
        store.update_member(mid, prompt_seeded=1, identity_prompt_hash="stable")
        self.plugin.sessions["running"] = {"id": "running", "status": "running", "workspace_id": "ws"}
        self.plugin.select_group(gid)
        self.switch_tab("members")
        roots = self.render()
        find_ui(roots["left_sidebar"], kind="avatar", size=32, variant="bauhaus")
        find_ui(roots["header_tools"], kind="avatar", size=18, seed="member:开发")
        find_ui(roots["main_view"], kind="avatar", size=64, seed="group:开发群")
        find_ui(roots["main_view"], kind="avatar", size=20, seed="member:开发")
        find_ui(roots["command_tab"], kind="avatar", size=28, seed="member:开发")
        self.click(roots["command_tab"], "edit_member", slot="command_tab")
        form = self.render()["command_tab"]
        before = {key: find_ui(form, key=key) for key in ("mf_display_name", "mf_role_prompt")}
        self.click(form, "avatar_variant", slot="command_tab", value="pixel")
        self.click(form, "avatar_roll", slot="command_tab")
        updated = self.render()["command_tab"]
        self.assertEqual({key: find_ui(updated, key=key) for key in before}, before)
        preview = find_ui(updated, kind="avatar", size=64, variant="pixel")
        self.assertNotEqual(preview["seed"], "member:开发")
        self.click(updated, "save_member", slot="command_tab",
                   inputs={"mf_display_name": "开发", "mf_role_prompt": "实现功能"})
        member = store.get_member(mid)
        self.assertEqual(member["avatar"]["seed"], preview["seed"])
        self.assertEqual((member["session_id"], member["prompt_seeded"], member["identity_prompt_hash"]),
                         ("running", 1, "stable"))
        self.assertEqual(store.member_for_session("running")["id"], mid)
        msg = store.append_message(gid, "member", "开发", "正在", sender_id=mid, status="streaming", session_id="running")
        main = self.render()["main_view"]
        sender = find_ui(main, key=f"msg-{msg['id']}")["sender"]
        self.assertEqual(sender["avatar_seed"], preview["seed"])
        self.assertEqual(sender["avatar_shape"], "squircle")
        item = find_ui(main, kind="chat_composer")["completions"][0]["items"][0]
        self.assertEqual((item["avatar_shape"], item["avatar_seed"]), ("squircle", preview["seed"]))
        store.append_message_delta(msg["id"], "处理")
        self.plugin.message_changed(gid, msg["id"])
        self.plugin.flush_render()
        frame = next(f for f in self.frames() if f.get("method") == "ui.render_patch")
        self.assertEqual(frame["params"]["node"]["sender"]["avatar_seed"], preview["seed"])
        self.reply(frame, {})
        self.assertNotIn("avatar", mcp.MEMBER_FIELDS)
        with self.assertRaises(ValueError):
            mcp.call_tool(self.plugin, {"tool_name":"update_member", "caller":"bot",
                                       "arguments":{"group_id":gid, "member_id":mid, "avatar":{"variant":"face"}}})
        public, _ = self.mcp_call("get_group", group_id=gid)
        self.assertNotIn("avatar", public["members"][0])
        self.assertNotIn("avatar", public["group"])
        store.remove_member(mid)
        self.plugin.group_changed()
        historical = find_ui(self.render()["main_view"], key=f"msg-{msg['id']}")["sender"]
        self.assertEqual(historical["avatar_seed"], "member:开发")

    def test_avatar_pick_is_desktop_only_and_cannot_overwrite_another_form(self):
        store = self.plugin.store
        gid = store.create_group("甲", "ws")["id"]
        other = store.create_group("乙", "ws")["id"]
        self.plugin.select_group(gid)
        self.render()
        self.slot_visible("command_tab", True)
        self.plugin.open_member_form()
        def pick(origin):
            self.plugin.handle_frame({"event":"ui.action","params":{
                "slot":"command_tab","source":"slot","origin":origin,"action_id":"avatar_pick",
                "payload":{"origin":"desktop", "revision":self.plugin.panel_revision},
            }})
            frame, = self.frames()
            return frame
        for origin in ("remote", None):
            toast = pick(origin)
            self.assertEqual(toast["event"], "app.toast")
            self.assertEqual(toast["params"]["message"], "请在桌面端选择本机图片")
        with patch.object(store, "import_avatar", return_value="/managed/file.png") as convert:
            request = pick("desktop")
            self.assertEqual(request["method"], "ui.pick_path")
            self.assertEqual(request["params"], {"prompt":"选择头像图片", "files":True, "multiple":False})
            self.action("cancel_member_form", slot="command_tab")
            self.plugin.open_member_form()
            self.reply(request, {"paths":["/private/photo.png"]})
            convert.assert_not_called()
            request = pick("desktop")
            self.plugin.select_group(other)
            self.plugin.open_member_form()
            self.reply(request, {"paths":["/private/photo.png"]})
            convert.assert_not_called()
            self.render()
            request = pick("desktop")
            self.reply(request, {"paths":["/private/photo.png"]})
            form = self.render()["command_tab"]
            find_ui(form, kind="avatar", src="/managed/file.png")
            self.assertNotIn("/private/photo.png", json.dumps(form))
            self.click(form, "avatar_restore", slot="command_tab")
            self.assertNotIn("src", self.plugin.panel_member_form["avatar"])

    def test_avatar_canvas_lead_slot_names_paging_and_group_settings(self):
        store = self.plugin.store
        gid = store.create_group("开发群", "ws")["id"]
        lead = store.add_member(gid, "规划者", "runner", is_lead=True)
        worker = store.add_member(gid, "开发", "runner", max_concurrency=2)
        for n in (1, 2):
            store.get_or_create_instance(worker["id"], n)
        for n in range(6):
            store.add_member(gid, f"成员{n}", "runner")
        self.plugin.select_group(gid)
        card = self.open_roster()
        roster = find_ui(card, key="member-roster")
        self.assertEqual(roster["node_style"]["radius"], 14)
        self.assertEqual(sum(n["kind"] == "avatar" and n["size"] == 25 for n in walk_ui(card)), 8)
        for n in (1, 2):
            row = find_ui(roster, key=f"select-member-{worker['id']}#{n}")
            self.assertEqual(row["payload"]["instance_slot"], n)
        self.assertFalse(any(n["kind"] == "vector" for n in walk_ui(card)))
        store.add_member(gid, "第九位", "runner")
        store.append_message(gid, "member", "开发", "@规划者", sender_id=worker["id"], mentions=["规划者"])
        self.plugin.group_changed()
        self.surface("view_options", "panel")
        self.surface("view_options", "tab")
        roots = self.render()
        find_ui(roots["popover"], key="roster-next")
        for slot, size in (("right_panel", 44), ("command_tab", 48)):
            stage = find_ui(roots[slot], key="collaboration-canvas")
            find_ui(stage, kind="avatar", size=size, shape="squircle")
            for n in (1, 2):
                find_ui(stage, key=f"slot-badge-{worker['id']}#{n}")
            key = f"select-member-{lead['id']}"
            self.click(find_ui(stage, key=key), "select_member", slot=slot)
            selected = self.render()[slot]
            find_ui(find_ui(selected, key="canvas-detail"), value="规划者")
            self.click(find_ui(selected, key="canvas-background"), "clear_selection", slot=slot)
            self.assertIsNone(self.plugin.selected_member)
        self.click(roots["right_panel"], "toggle_canvas_names", slot="right_panel")
        roots = self.render()
        for slot in ("right_panel", "command_tab"):
            stage = find_ui(roots[slot], key="collaboration-canvas")
            self.assertFalse(any(n.get("key", "").startswith("canvas-name-") for n in walk_ui(stage)))
            find_ui(stage, key=f"slot-badge-{worker['id']}#1")
        self.switch_tab("settings")
        panel = self.render()["command_tab"]
        original = find_ui(panel, key="gs_name")
        self.click(panel, "avatar_roll", slot="command_tab")
        updated = self.render()["command_tab"]
        self.assertEqual(original, find_ui(updated, key="gs_name"))
        seed = find_ui(updated, size=64, kind="avatar")["seed"]
        self.click(updated, "save_group_settings", slot="command_tab", inputs={
            "gs_name":"新群名","gs_context_warn_percent":"70","gs_watchdog_idle_seconds":"600","gs_watchdog_tool_seconds":"1800"})
        self.assertEqual(store.get_group(gid)["avatar"]["seed"], seed)

    def test_upward_canvas_arrow_stops_below_name_and_follows_name_toggle(self):
        store = self.plugin.store
        gid = store.create_group("画布", "ws")["id"]
        lead = store.add_member(gid, "规划者", "runner", is_lead=True)
        workers = [store.add_member(gid, f"成员{i}", "runner") for i in range(4)]
        store.append_message(gid, "member", "成员3", "@规划者", sender_id=workers[-1]["id"], mentions=["规划者"])
        self.plugin.select_group(gid)
        self.surface("view_options", "panel")
        self.surface("view_options", "tab")
        for names in (True, False):
            roots = self.render()
            for slot in ("right_panel", "command_tab"):
                stage = find_ui(roots[slot], key="collaboration-canvas")
                lead_box = find_ui(stage, key=f"select-member-{lead['id']}")["node_style"]
                arrow, = [cmd for cmd in find_ui(stage, kind="vector")["commands"] if cmd["kind"] == "polygon"]
                tip = arrow["points"][0]
                clearance = tip[1] - lead_box["top"] - lead_box["height"]
                self.assertAlmostEqual(clearance, 29 if names else 6)
                if names:
                    label = find_ui(stage, key=f"canvas-name-{lead['id']}")["node_style"]
                    self.assertGreater(tip[1], lead_box["top"] + label["top"] + label["height"])
            if names:
                self.click(roots["command_tab"], "toggle_canvas_names", slot="command_tab")

    def test_template_avatar_replaces_only_the_preview_before_save(self):
        store = self.plugin.store
        template = store.create_member_template("审核", "runner", model="model", thinking_level="high")
        self.action("open_member_templates", slot="left_sidebar")
        self.slot_visible("command_tab", True)
        command_tab = self.render()["command_tab"]
        find_ui(command_tab, kind="avatar", size=28, shape="squircle", seed="member:审核")
        self.click(command_tab, "edit_member_template", slot="command_tab")
        edit = self.render()["command_tab"]
        self.click(edit, "avatar_variant", slot="command_tab", value="bauhaus")
        self.click(edit, "avatar_roll", slot="command_tab")
        updated = self.render()["command_tab"]
        for key in ("mf_display_name", "mf_role_prompt"):
            self.assertEqual(find_ui(updated, key=key), find_ui(edit, key=key))
        self.assertEqual(store.get_member_template(template["id"]), template)
        seed = find_ui(updated, kind="avatar", size=64, variant="bauhaus")["seed"]
        self.click(updated, "save_member_template", slot="command_tab",
                   inputs={"mf_display_name": "审核", "mf_role_prompt": "检查回归"})
        self.assertEqual(store.get_member_template(template["id"])["avatar"], {"variant":"bauhaus","seed":seed})

    def test_avatar_name_seeds_are_consistent_across_groups_templates_and_fallbacks(self):
        store = self.plugin.store
        group_a = store.create_group("研发甲", "ws")
        group_b = store.create_group("研发乙", "ws")
        member_a = store.add_member(group_a["id"], " 规划者 ", "runner")
        member_b = store.add_member(group_b["id"], "规划者", "runner")
        template = store.create_member_template("规划者", "runner")
        self.assertEqual(group_a["avatar"], {"variant": "bauhaus", "seed": "group:研发甲"})
        self.assertEqual(group_b["avatar"], {"variant": "bauhaus", "seed": "group:研发乙"})
        expected = {"variant": "face", "seed": "member:规划者"}
        self.assertEqual(member_a["avatar"], expected)
        self.assertEqual(member_b["avatar"], expected)
        self.assertEqual(template["avatar"], expected)
        self.assertEqual(avatars.seed_for_name("member", "  ", "fallback-1"), "member:fallback-1")
        self.assertEqual(avatars.seed_for_name("template", "", "tpl-1"), "member:tpl-1")
        self.assertEqual(avatars.seed_for_name("group", " ", "grp-1"), "group:grp-1")
        self.assertEqual(
            ui._portrait({"id": "m1", "display_name": "审校"}, "展示", 28, "accent")["seed"],
            "member:审校",
        )
        self.assertEqual(
            ui._portrait({"id": "g1", "name": "核心群"}, "核心群", 32, "accent", scope="group")["seed"],
            "group:核心群",
        )
        self.assertEqual(
            ui._sender_avatar({}, "m1", name="已删除成员")["avatar_seed"],
            "member:已删除成员",
        )
        self.assertEqual(
            ui._sender_avatar({"id": "g1", "name": "核心群"}, "g1", scope="group")["avatar_seed"],
            "group:核心群",
        )

        # 新建成员保存时未点随机，自动按最终名称生成种子，与同名模版完全一致。
        self.plugin.select_group(group_a["id"])
        self.slot_visible("command_tab", True)
        self.plugin.open_member_form()
        form = self.render()["command_tab"]
        self.assertFalse(self.plugin.panel_member_form["avatar_seed_custom"])
        self.click(form, "save_member", slot="command_tab",
                   inputs={"mf_display_name": "新成员", "mf_role_prompt": ""})
        created = next(m for m in store.list_members(group_a["id"]) if m["display_name"] == "新成员")
        tpl_same = store.create_member_template("新成员", "runner")
        self.assertEqual(created["avatar"], tpl_same["avatar"])

    def test_avatar_legacy_uuid_seeds_migrate_and_custom_random_seeds_survive(self):
        store = self.plugin.store
        group = store.create_group("老群聊", "ws")
        gid = group["id"]
        mid = store.add_member(gid, "老成员", "runner")["id"]
        tid = store.create_member_template("老模版", "runner")["id"]
        managed = Path(store._data_path("avatars"))
        managed.mkdir(parents=True, exist_ok=True)
        image_file = managed / ("b" * 64 + ".png")
        image_file.write_bytes(b"\x89PNG\r\n\x1a\n")

        with store.connection:
            store.connection.execute(
                "UPDATE groups SET avatar_json=? WHERE id=?",
                (json.dumps({"variant": "pixel", "seed": f"group:{gid}"}), gid),
            )
            store.connection.execute(
                "UPDATE group_members SET avatar_json=? WHERE id=?",
                (json.dumps({"variant": "bauhaus", "seed": f"member:{mid}"}), mid),
            )
            store.connection.execute(
                "UPDATE member_templates SET avatar_json=? WHERE id=?",
                (json.dumps({"variant": "pixel", "seed": f"template:{tid}"}), tid),
            )
        self.assertEqual(store.get_group(gid)["avatar"], {"variant": "pixel", "seed": "group:老群聊"})
        self.assertEqual(store.get_member(mid)["avatar"], {"variant": "bauhaus", "seed": "member:老成员"})
        self.assertEqual(store.get_member_template(tid)["avatar"], {"variant": "pixel", "seed": "member:老模版"})

        # 带自定义图片 src 的历史 UUID 种子在 decode 阶段保留原 seed，改名时同步为新名称并保留 variant 与 src。
        with store.connection:
            store.connection.execute(
                "UPDATE group_members SET avatar_json=? WHERE id=?",
                (json.dumps({"variant": "pixel", "seed": f"member:{mid}", "file": image_file.name}), mid),
            )
        loaded = store.get_member(mid)
        self.assertEqual(loaded["avatar"], {"variant": "pixel", "seed": f"member:{mid}", "src": str(image_file)})
        renamed = store.update_member(mid, display_name="升级成员")
        self.assertEqual(renamed["avatar"], {"variant": "pixel", "seed": "member:升级成员", "src": str(image_file)})

        # 用户手动随机种子在读取与改名后均完整保留。
        random_group = {"variant": "pixel", "seed": "rand-group-seed"}
        random_member = {"variant": "bauhaus", "seed": "rand-member-seed", "src": str(image_file)}
        random_tpl = {"variant": "pixel", "seed": "rand-tpl-seed"}
        store.update_group(gid, avatar=random_group)
        store.update_member(mid, avatar=random_member)
        store.update_member_template(tid, avatar=random_tpl)
        self.assertEqual(store.update_group(gid, name="新老群")["avatar"], random_group)
        self.assertEqual(store.update_member(mid, display_name="改名成员")["avatar"], random_member)
        self.assertEqual(store.update_member_template(tid, name="改名模版")["avatar"], random_tpl)

        # is_default_seed 精确识别当前名种子与历史 UUID 种子（含 template:<id>），不误判空 ID。
        self.assertTrue(avatars.is_default_seed("group", "group:老群聊", "老群聊", gid))
        self.assertTrue(avatars.is_default_seed("group", f"group:{gid}", "老群聊", gid))
        self.assertTrue(avatars.is_default_seed("template", f"template:{tid}", "老模版", tid))
        self.assertTrue(avatars.is_default_seed("template", f"member:{tid}", "老模版", tid))
        self.assertTrue(avatars.is_default_seed("template", "member:老模版", "老模版", tid))
        self.assertFalse(avatars.is_default_seed("member", "member:", "老成员", ""))
        self.assertFalse(avatars.is_default_seed("member", "rand-member-seed", "老成员", mid))

    def test_avatar_enter_resets_seed_without_losing_focus_or_touching_numbers(self):
        store = self.plugin.store
        gid = store.create_group("初始群", "ws")["id"]
        mid = store.add_member(gid, "执行者", "runner", model="model", thinking_level="high")["id"]
        tid = store.create_member_template("审核模版", "runner", model="model", thinking_level="high")["id"]
        managed = Path(store._data_path("avatars"))
        managed.mkdir(parents=True, exist_ok=True)
        image_file = managed / ("c" * 64 + ".png")
        image_file.write_bytes(b"\x89PNG\r\n\x1a\n")
        self.plugin.select_group(gid)

        # 1) 成员名称框回车：随机 -> 回车重置 -> 空回车不破坏 -> 过期 revision 忽略 -> 连续回车幂等
        self.switch_tab("members")
        roots = self.render()
        self.click(roots["command_tab"], "edit_member", slot="command_tab")
        form_ui = self.render()["command_tab"]
        self.assertFalse(any("恢复按名字" in n.get("label", "") for n in walk_ui(form_ui)))
        self.assertFalse(any(n.get("action_id") == "avatar_restore" for n in walk_ui(form_ui)))
        rev = self.plugin.panel_revision
        self.click(form_ui, "avatar_variant", slot="command_tab", value="pixel")
        self.click(form_ui, "avatar_roll", slot="command_tab")
        self.assertTrue(self.plugin.panel_member_form["avatar_seed_custom"])
        rolled = self.plugin.panel_member_form["avatar"]["seed"]
        self.assertNotEqual(rolled, "member:执行者")

        # 附加自定义图片，验证回车重置保留 variant 与 src，且恢复按钮文案为「恢复生成头像」。
        self.plugin.panel_member_form["avatar"]["src"] = str(image_file)
        with_img = self.render()["command_tab"]
        self.assertEqual(find_ui(with_img, action_id="avatar_restore")["label"], "恢复生成头像")

        # 过期 revision 和空名回车都不破坏当前随机种子。
        self.action(f"mf_text_{rev - 1}", slot="command_tab", value="忽略的名字")
        self.assertEqual(self.plugin.panel_member_form["avatar"]["seed"], rolled)
        self.action(f"mf_text_{rev}", slot="command_tab", value="   ")
        self.assertEqual(self.plugin.panel_member_form["avatar"]["seed"], rolled)
        self.assertTrue(self.plugin.panel_member_form["avatar_seed_custom"])
        self.assertEqual(self.plugin.panel_member_form["display_name"], "   ")

        # 有效名称回车重置并保留草稿、variant、src、不递增 revision。
        self.action(f"mf_text_{rev}", slot="command_tab", value=" 新执行者 ")
        self.assertEqual(self.plugin.panel_revision, rev)
        self.assertFalse(self.plugin.panel_member_form["avatar_seed_custom"])
        self.assertEqual(
            self.plugin.panel_member_form["avatar"],
            {"variant": "pixel", "seed": "member:新执行者", "src": str(image_file)},
        )
        updated_ui = self.render()["command_tab"]
        self.assertEqual(find_ui(updated_ui, key="mf_display_name")["value"], " 新执行者 ")
        self.assertEqual(find_ui(updated_ui, kind="avatar", size=64)["seed"], "member:新执行者")
        # 连续回车幂等
        self.action(f"mf_text_{rev}", slot="command_tab", value=" 新执行者 ")
        self.assertEqual(self.plugin.panel_member_form["avatar"]["seed"], "member:新执行者")
        self.assertEqual(self.plugin.panel_revision, rev)
        self.assertFalse(self.plugin.panel_member_form["avatar_seed_custom"])
        # 点「恢复生成头像」仅移除 src，保留按名生成的种子。
        self.click(updated_ui, "avatar_restore", slot="command_tab")
        self.assertEqual(self.plugin.panel_member_form["avatar"], {"variant": "pixel", "seed": "member:新执行者"})
        self.click(self.render()["command_tab"], "save_member", slot="command_tab",
                   inputs={"mf_display_name": "新执行者", "mf_role_prompt": ""})
        self.assertEqual(store.get_member(mid)["avatar"], {"variant": "pixel", "seed": "member:新执行者"})

        # 2) 模版名称框回车
        self.action("open_member_templates", slot="left_sidebar")
        command_tab = self.render()["command_tab"]
        self.click(command_tab, "edit_member_template", slot="command_tab")
        tpl_ui = self.render()["command_tab"]
        tpl_rev = self.plugin.template_revision
        self.click(tpl_ui, "avatar_roll", slot="command_tab")
        self.assertTrue(self.plugin.template_form["avatar_seed_custom"])
        self.action(f"mf_text_{tpl_rev}", slot="command_tab", value="新模版")
        self.assertEqual(self.plugin.template_revision, tpl_rev)
        self.assertFalse(self.plugin.template_form["avatar_seed_custom"])
        self.assertEqual(self.plugin.template_form["avatar"]["seed"], "member:新模版")
        self.click(self.render()["command_tab"], "save_member_template", slot="command_tab",
                   inputs={"mf_display_name": "新模版", "mf_role_prompt": ""})
        self.assertEqual(store.get_member_template(tid)["avatar"]["seed"], "member:新模版")

        # 3) 群设置：gs_name_{rev} 回车重置并保留草稿；数值草稿不影响头像。
        self.switch_tab("settings")
        settings_ui = self.render()["command_tab"]
        gs_rev = self.plugin.panel_revision
        self.assertEqual(find_ui(settings_ui, key="gs_name")["action_id"], f"gs_name_{gs_rev}")
        self.assertEqual(find_ui(settings_ui, key="gs_context_warn_percent")["action_id"], f"gs_context_warn_percent_{gs_rev}")
        self.assertEqual(find_ui(settings_ui, key="gs_watchdog_idle_seconds")["action_id"], f"gs_watchdog_idle_seconds_{gs_rev}")
        self.click(settings_ui, "avatar_roll", slot="command_tab")
        gs_rolled = self.plugin.panel_group_settings["avatar"]["seed"]
        self.assertTrue(self.plugin.panel_group_settings["avatar_seed_custom"])
        self.action(f"gs_context_warn_percent_{gs_rev}", slot="command_tab", value="85")
        self.assertEqual(self.plugin.panel_group_settings["avatar"]["seed"], gs_rolled)
        self.assertTrue(self.plugin.panel_group_settings["avatar_seed_custom"])
        self.action(f"gs_name_{gs_rev}", slot="command_tab", value="")
        self.assertEqual(self.plugin.panel_group_settings["avatar"]["seed"], gs_rolled)
        self.action(f"gs_name_{gs_rev}", slot="command_tab", value="改后群名")
        self.assertEqual(self.plugin.panel_revision, gs_rev)
        self.assertFalse(self.plugin.panel_group_settings["avatar_seed_custom"])
        self.assertEqual(self.plugin.panel_group_settings["avatar"]["seed"], "group:改后群名")
        after_gs = self.render()["command_tab"]
        self.assertEqual(find_ui(after_gs, key="gs_name")["value"], "改后群名")
        self.assertEqual(find_ui(after_gs, kind="avatar", size=64)["seed"], "group:改后群名")
        self.click(after_gs, "save_group_settings", slot="command_tab", inputs={
            "gs_name": "改后群名", "gs_context_warn_percent": "70", "gs_watchdog_idle_seconds": "600", "gs_watchdog_tool_seconds": "1800",
        })
        self.assertEqual(store.get_group(gid)["avatar"]["seed"], "group:改后群名")

    def test_avatar_rename_sync_via_mcp_and_direct_save_respects_custom_flag(self):
        store = self.plugin.store
        gid = store.create_group("项目群", "ws")["id"]
        mid = store.add_member(gid, "研发", "runner", model="model", thinking_level="high")["id"]
        # 写入用户选过风格的历史 UUID 种子
        with store.connection:
            store.connection.execute(
                "UPDATE groups SET avatar_json=? WHERE id=?",
                (json.dumps({"variant": "pixel", "seed": f"group:{gid}"}), gid),
            )
            store.connection.execute(
                "UPDATE group_members SET avatar_json=? WHERE id=?",
                (json.dumps({"variant": "bauhaus", "seed": f"member:{mid}"}), mid),
            )

        # MCP 改名自动同步种子并保留 variant
        self.mcp_call("update_group", group_id=gid, name="新项目群")
        self.mcp_call("update_member", group_id=gid, member_id=mid, display_name="新研发")
        self.assertEqual(store.get_group(gid)["avatar"], {"variant": "pixel", "seed": "group:新项目群"})
        self.assertEqual(store.get_member(mid)["avatar"], {"variant": "bauhaus", "seed": "member:新研发"})

        # 桌面未点随机直接改名保存，自动按新名同步种子
        self.plugin.select_group(gid)
        self.switch_tab("members")
        self.click(self.render()["command_tab"], "edit_member", slot="command_tab")
        self.click(self.render()["command_tab"], "save_member", slot="command_tab",
                   inputs={"mf_display_name": "直接改名", "mf_role_prompt": ""})
        self.assertEqual(store.get_member(mid)["avatar"], {"variant": "bauhaus", "seed": "member:直接改名"})

        # 手动点随机后再改名保存，以及 MCP 再改名，都保留随机种子
        self.click(self.render()["command_tab"], "edit_member", slot="command_tab")
        self.click(self.render()["command_tab"], "avatar_roll", slot="command_tab")
        rolled_seed = self.plugin.panel_member_form["avatar"]["seed"]
        self.click(self.render()["command_tab"], "save_member", slot="command_tab",
                   inputs={"mf_display_name": "随机成员", "mf_role_prompt": ""})
        self.assertEqual(store.get_member(mid)["avatar"]["seed"], rolled_seed)
        self.mcp_call("update_member", group_id=gid, member_id=mid, display_name="MCP再改名")
        self.assertEqual(store.get_member(mid)["avatar"]["seed"], rolled_seed)

        # 群设置手动点随机后保存及 MCP 改名也保留随机种子
        self.switch_tab("settings")
        self.click(self.render()["command_tab"], "avatar_roll", slot="command_tab")
        rolled_group = self.plugin.panel_group_settings["avatar"]["seed"]
        self.click(self.render()["command_tab"], "save_group_settings", slot="command_tab", inputs={
            "gs_name": "随机群名", "gs_context_warn_percent": "70", "gs_watchdog_idle_seconds": "600", "gs_watchdog_tool_seconds": "1800",
        })
        self.assertEqual(store.get_group(gid)["avatar"]["seed"], rolled_group)
        self.mcp_call("update_group", group_id=gid, name="MCP再改群名")
        self.assertEqual(store.get_group(gid)["avatar"]["seed"], rolled_group)

    def test_avatar_seed_custom_recomputed_on_form_switch_and_template_apply(self):
        store = self.plugin.store
        gid = store.create_group("切换测试", "ws")["id"]
        custom_member = store.add_member(
            gid, "定制者", "runner", model="model", thinking_level="high",
            avatar={"variant": "pixel", "seed": "custom-member-seed"},
        )
        default_member = store.add_member(gid, "默认者", "runner", model="model", thinking_level="high")
        default_tpl = store.create_member_template("默认模版", "runner", model="model", thinking_level="high")
        custom_tpl = store.create_member_template(
            "定制模版", "runner", model="model", thinking_level="high",
            avatar={"variant": "bauhaus", "seed": "custom-tpl-seed"},
        )
        self.plugin.select_group(gid)

        # 切换编辑对象：定制 -> 默认 -> 新建
        self.plugin.open_member_form(custom_member)
        self.assertTrue(self.plugin.panel_member_form["avatar_seed_custom"])
        self.plugin.open_member_form(default_member)
        self.assertFalse(self.plugin.panel_member_form["avatar_seed_custom"])

        # 应用模版：先在新建表单点随机，再应用默认模版 -> 重算为 False；再应用定制模版 -> 重算为 True
        self.plugin.open_member_form()
        self.switch_tab("members")
        self.click(self.render()["command_tab"], "avatar_roll", slot="command_tab")
        self.assertTrue(self.plugin.panel_member_form["avatar_seed_custom"])
        self.action("apply_member_template", slot="command_tab", template_id=default_tpl["id"])
        self.assertFalse(self.plugin.panel_member_form["avatar_seed_custom"])
        self.action("apply_member_template", slot="command_tab", template_id=custom_tpl["id"])
        self.assertTrue(self.plugin.panel_member_form["avatar_seed_custom"])
        self.assertEqual(self.plugin.panel_member_form["avatar"]["seed"], "custom-tpl-seed")
        self.action("apply_member_template", slot="command_tab", template_id=default_tpl["id"])
        self.assertFalse(self.plugin.panel_member_form["avatar_seed_custom"])

        # 成员另存为模版：定制成员 -> True；默认成员 -> False
        self.plugin.open_template_form(member=custom_member)
        self.assertTrue(self.plugin.template_form["avatar_seed_custom"])
        self.plugin.open_template_form(member=default_member)
        self.assertFalse(self.plugin.template_form["avatar_seed_custom"])
        self.plugin.open_template_form(template=custom_tpl)
        self.assertTrue(self.plugin.template_form["avatar_seed_custom"])
        self.plugin.open_template_form(template=default_tpl)
        self.assertFalse(self.plugin.template_form["avatar_seed_custom"])
        self.plugin.open_template_form()
        self.assertFalse(self.plugin.template_form["avatar_seed_custom"])

    def test_canvas_geometry_with_and_without_lead_and_expanded_slots(self):
        store = self.plugin.store
        self.surface("view_options", "card")
        self.surface("view_options", "panel")
        for lead in (True, False):
            group = store.create_group(f"画布 {lead}", "ws")
            gid = group["id"]
            members = [store.add_member(gid, "规划者", "runner", is_lead=lead),
                       store.add_member(gid, "执行者", "runner", max_concurrency=5),
                       store.add_member(gid, "验收者", "runner")]
            for slot in range(1, 6):
                store.get_or_create_instance(members[1]["id"], slot)
            store.append_message(gid, "member", "规划者", "@执行者", sender_id=members[0]["id"], mentions=["执行者"])
            store.append_message(gid, "member", "执行者-1", "@验收者", sender_id=members[1]["id"],
                                 instance_slot=1, mentions=["验收者"])
            for count in range(3, 9):
                if count > 3:
                    members.append(store.add_member(gid, f"开发-{count}", "runner"))
                self.plugin.select_group(gid)
                self.surface("view_options", "tab")
                roots = self.render()
                for surface, width in (("right_panel", 360), ("command_tab", ui._wide_canvas_metrics(count + 5)[0])):
                    with self.subTest(lead=lead, count=count, surface=surface):
                        root = roots[surface]
                        stage = find_ui(root, key="collaboration-canvas")
                        self.assertEqual(stage["node_style"]["position"], "relative")
                        self.assertEqual(stage["node_style"]["width"], width)
                        self.assertNotIn("action_id", stage)
                        reset = find_ui(stage, key="canvas-background")
                        self.assertEqual(reset["children"], [])
                        self.assertEqual(reset["node_style"]["position"], "absolute")
                        self.assertEqual(reset["action_id"], "clear_selection")
                        layers = stage["children"]
                        self.assertLess(layers.index(find_ui(stage, kind="vector")), layers.index(reset))
                        nodes = [n for n in stage["children"] if n["key"].startswith("select-member-")]
                        self.assertEqual(len(nodes), count + 5)
                        rects = []
                        for node in nodes:
                            self.assertGreater(layers.index(node), layers.index(reset))
                            style = node["node_style"]
                            self.assertEqual(style["position"], "absolute")
                            x, y = style["left"], style["top"]
                            right, bottom = x + style["width"], y + style["height"]
                            self.assertGreaterEqual(min(x, y), 8)
                            self.assertLessEqual(right, width - 8)
                            self.assertLessEqual(bottom, stage["node_style"]["height"] - 8)
                            for x1, y1, x2, y2 in rects:
                                self.assertTrue(right <= x1 or bottom <= y1 or x >= x2 or y >= y2)
                            rects.append((x, y, right, bottom))
                        self.assertEqual(rects[0][0] + rects[0][2], width)
                        self.assertEqual(rects[0][1], rects[1][1])
                        self.assertLess(rects[1][0], rects[0][0])
                        for node in nodes:
                            size = 48 if surface == "command_tab" else 44
                            self.assertEqual((node["node_style"]["width"], node["node_style"]["height"]), (size, size))
                            find_ui(node, kind="avatar", size=size, shape="squircle", variant="face")
                            self.assertIn("上下文", node["tooltip"])
                        commands = find_ui(stage, kind="vector")["commands"]
                        self.assertIn("$accent", {c.get("stroke") for c in commands})
                        self.assertIn("$border.hairline", {c.get("stroke") for c in commands})
                        self.assertTrue(any(c["kind"] == "polygon" for c in commands))

    def test_dense_canvas_all_directed_edges_clear_avatars_and_names(self):
        # 独立用参数区间裁剪检验每段，包含平行、端点及只擦过矩形边界的情形。
        def intersects(a, b, box):
            enter, leave = 0, 1
            for axis in (0, 1):
                lo, hi = box[axis], box[axis + 2]
                delta = b[axis] - a[axis]
                if delta == 0:
                    if not lo <= a[axis] <= hi:
                        return False
                    continue
                t0, t1 = sorted(((lo - a[axis]) / delta, (hi - a[axis]) / delta))
                enter, leave = max(enter, t0), min(leave, t1)
                if enter > leave:
                    return False
            return True

        group = {"id": "dense", "topic_id": "topic"}
        for surface, count in (("right_panel", 11), ("command_tab", 13)):
            members = [{"id": f"m{i}", "display_name": f"成员{i}", "is_lead": i == 0,
                        "max_concurrency": 2 if i == 1 else 1} for i in range(count - 2)]
            slots = {"m1#1": {}, "m1#2": {}}
            names = {m["id"]: m["display_name"] for m in members}
            names.update({"m1#1": "成员1-1", "m1#2": "成员1-2"})
            # 槽位归属边首先建立，随后由同方向的接力事件补上箭头。
            pairs = [("m1", key) for key in slots]
            pairs.extend((a, b) for a in names for b in names if a != b and not (a == "m1" and b in slots))
            events = []
            for index, (source, target) in enumerate(pairs):
                mid, _, slot = source.partition("#")
                events.append({"id": index, "sender_type": "member", "sender_id": mid,
                               "instance_slot": int(slot) if slot else None,
                               "mentions": [names[target]], "reply_member": None})
            for show_names in (True, False):
                with self.subTest(surface=surface, show_names=show_names):
                    root = ui._canvas(group, members, slots, events, None, surface, show_names)
                    stage = find_ui(root, key="collaboration-canvas")
                    obstacles = {}
                    for key in names:
                        node = find_ui(stage, key=f"select-member-{key}")
                        style = node["node_style"]
                        x, y = style["left"], style["top"]
                        left, right = x, x + style["width"]
                        bottom = y + style["height"]
                        if show_names:
                            label = find_ui(node, key=f"canvas-name-{key}")["node_style"]
                            left, right = x + label["left"], x + label["left"] + label["width"]
                            bottom = y + label["top"] + label["height"]
                        obstacles[key] = (left - 4, y - 4, right + 4, bottom + 4)
                    layers = [node["commands"] for node in stage["children"] if node["kind"] == "vector"]
                    self.assertGreater(len(layers), 1)
                    routes = []
                    for layer in layers:
                        self.assertLessEqual(sum(len(cmd["points"]) for cmd in layer), 256)
                        for line, arrow in zip(layer[::2], layer[1::2], strict=True):
                            self.assertEqual((line["kind"], arrow["kind"]), ("polyline", "polygon"))
                            points = line["points"]
                            self.assertEqual(tuple(points[-1]), tuple(arrow["points"][0]))
                            routes.append(points)
                    self.assertEqual(len(routes), count * (count - 1))
                    for (source, target), points in zip(pairs, routes, strict=True):
                        for key, box in obstacles.items():
                            if key not in (source, target):
                                self.assertFalse(any(intersects(a, b, box) for a, b in zip(points, points[1:])),
                                                 f"{source} → {target} 穿过 {key}: {points}")

    def test_canvas_cross_layer_links_bypass_middle_row(self):
        store = self.plugin.store
        gid = store.create_group("跨层交接", "ws")["id"]
        lead = store.add_member(gid, "规划者", "runner", is_lead=True)
        workers = [store.add_member(gid, f"执行者{i}", "runner") for i in range(2)]
        review = store.add_member(gid, "审核者", "runner")
        for source, target in ((lead, review), (review, lead)):
            store.append_message(gid, "member", source["display_name"], "交接", sender_id=source["id"],
                                 mentions=[target["display_name"]])
        self.plugin.select_group(gid)
        self.surface("view_options", "card")
        self.surface("view_options", "panel")
        self.surface("view_options", "tab")
        self.action("select_member", slot="right_panel", member_id=lead["id"])
        roots = self.render()
        for slot in ("right_panel", "command_tab"):
            stage = find_ui(roots[slot], key="collaboration-canvas")
            routes = [c for c in find_ui(stage, kind="vector")["commands"] if c["kind"] == "polyline"]
            self.assertEqual(len(routes), 2)
            for route in routes:
                self.assertEqual(route["stroke"], "$accent")
                for worker in workers:
                    rect = find_ui(stage, key=f"select-member-{worker['id']}")["node_style"]
                    for (x1, y1), (x2, y2) in zip(route["points"], route["points"][1:]):
                        self.assertTrue(max(x1, x2) < rect["left"] or min(x1, x2) > rect["left"] + rect["width"]
                                        or max(y1, y2) < rect["top"] or min(y1, y2) > rect["top"] + rect["height"])

    def test_canvas_card_pages_all_ten_members_without_changing_selection(self):
        store = self.plugin.store
        gid = store.create_group("十人协作", "ws")["id"]
        members = [store.add_member(gid, f"成员{i}", "runner", is_lead=i == 9) for i in range(10)]
        store.append_message(gid, "user", "你", "开始")
        self.plugin.select_group(gid)
        first = self.open_roster()
        self.assertTrue(find_ui(first, key="roster-prev")["disabled"])
        self.click(find_ui(first, key="roster-next"), "roster_page", slot="popover")
        second = self.render()["popover"]
        self.assertTrue(find_ui(second, key="roster-next")["disabled"])
        seen = []
        for page, label, count in ((first, "1/2", 8), (second, "2/2", 2)):
            find_ui(page, value=label)
            self.assertFalse(any(n["kind"] == "scroll" for n in walk_ui(page)))
            nodes = [n for n in walk_ui(page) if n.get("key", "").startswith("select-member-")]
            self.assertEqual(len(nodes), count)
            seen.extend(n["payload"]["member_id"] for n in nodes)
        self.assertCountEqual(seen, [m["id"] for m in members])
        key = f"select-member-{seen[-1]}"
        self.click(find_ui(second, key=key), "select_member", slot="popover")
        selected = self.render()["popover"]
        self.assertEqual(find_ui(selected, key=f"select-member-{seen[-1]}")["node_style"]["border_color"], "$accent")
        self.click(find_ui(selected, key="roster-prev"), "roster_page", slot="popover")
        find_ui(self.render()["popover"], value="1/2")
        self.assertEqual(self.plugin.selected_member, (seen[-1], None))

    def test_roster_canvas_focus_and_slot_follow_up_preserve_main_draft(self):
        store = self.plugin.store
        group = store.create_group("协作", "ws")
        gid, tid = group["id"], group["topic_id"]
        lead = store.add_member(gid, "规划", "runner", is_lead=True)
        worker = store.add_member(gid, "测试", "runner", max_concurrency=2)
        instance = store.get_or_create_instance(worker["id"], 2)
        store.update_instance(instance["id"], session_id="worker-2")
        self.plugin.sessions["worker-2"] = {"id": "worker-2", "status": "running"}
        quote = store.append_message(gid, "member", "规划", "问题", sender_id=lead["id"])
        self.plugin.select_group(gid)
        self.action("reply", msg_id=quote["id"])
        self.action(f"send:{gid}:{tid}", value="尚未发送")
        self.slot_visible("popover", True)
        self.slot_visible("command_tab", True)
        self.surface("view_options", "tab")
        roots = self.render()
        original = find_ui(roots["main_view"], key=ui.COMPOSER_KEY)
        self.assertTrue(original["allow_images"])
        self.assertIn("问题", original["reply_to"]["label"])
        roster, command_tab = roots["popover"], roots["command_tab"]
        lead_row = find_ui(roster, key=f"select-member-{lead['id']}")
        worker_key = f"select-member-{worker['id']}#2"
        node = find_ui(command_tab, key=worker_key)
        self.click(lead_row, "select_member", slot="popover")
        request, = self.frames()
        self.assertEqual(request["params"], {"entry_id": "view_options", "open": True, "mode": "panel"})
        self.assertEqual(self.plugin.selected_member, (lead["id"], None))
        self.click(node, "select_member", slot="command_tab")
        self.assertEqual(self.plugin.selected_member, (worker["id"], 2))
        roots = self.render()
        self.assertNotIn("main_view", roots)
        self.assertEqual(find_ui(roots["popover"], key=worker_key)["node_style"]["bg"], "$tint.selected")
        command_tab = roots["command_tab"]
        self.click(find_ui(command_tab, key="canvas-detail"), "mention_member", slot="command_tab")
        command_tab = self.render()["command_tab"]
        quick = find_ui(command_tab, key=ui.QUICK_KEY)
        self.assertEqual(quick["surface"], "tinted")
        self.assertEqual(quick["value"], "@测试-2 ")
        self.assertIn("测试-2", [item["value"] for item in quick["completions"][0]["items"]])
        self.assertNotIn("reply_to", quick)
        self.assertFalse(quick["allow_images"])
        self.action(f"canvas_send:{gid}:old-topic", slot="command_tab", trigger="submit", value="过期发送")
        self.action("canvas_send", slot="command_tab", group_id=gid, topic_id="old-topic", inputs={ui.QUICK_KEY: "旧"})
        self.assertEqual(self.frames(), [])
        self.assertEqual(self.plugin.quick_draft, "@测试-2 ")
        for key, mode in [("canvas-send-alternate", "queue"), ("canvas-send", "steer")]:
            button = find_ui(command_tab, key=key)
            self.assertEqual(button["include_input_keys"], [ui.QUICK_KEY])
            self.click(button, "canvas_send", slot="command_tab",
                       inputs={ui.QUICK_KEY: "@测试-2 继续", ui.COMPOSER_KEY: "尚未发送"},
                       input_images={ui.COMPOSER_KEY: [{"path": "不应读取.png"}]})
            request, = [f for f in self.frames() if f.get("method") == "core.submit_follow_up"]
            self.assertEqual((request["params"]["session_id"], request["params"]["mode"]), ("worker-2", mode))
            self.assertEqual(self.plugin.quick_draft, "")
            self.assertEqual(self.plugin.composer_draft, "尚未发送")
            self.assertEqual(self.plugin.reply_to_msg_id, quote["id"])
            self.assertEqual(self.plugin.composer_revision, original["revision"])
            if mode == "queue":
                self.reply(request, {"outcome": "queued", "queued_id": "q-canvas"})
                roots = self.render()
                command_tab = roots["command_tab"]
                self.assertEqual(find_ui(roots["main_view"], key=ui.COMPOSER_KEY)["reply_to"], original["reply_to"])

    def test_workspace_intents_survive_both_visibility_notifications_and_return_to_panel(self):
        store = self.plugin.store
        gid = store.create_group("工作台", "ws")["id"]
        member = store.add_member(gid, "开发", "runner")
        self.plugin.select_group(gid)
        panel = self.render()["right_panel"]
        self.assertFalse(any(n["kind"] == "segmented" for n in walk_ui(panel)))
        find_ui(panel, value="点击画布成员查看发言与快捷操作")
        gear = find_ui(panel, icon="settings", tooltip="成员、设置与历史会话")
        self.click(gear, "open_group_workspace", slot="right_panel")
        request, = self.frames()
        self.assertEqual(request["params"], {"entry_id": "view_options", "mode": "tab", "open": True})
        self.assertEqual(self.plugin.pending_tab_section, "members")
        self.slot_visible("main_view", False)
        self.slot_visible("right_panel", False)
        self.surface("view_options", "tab")
        roots = self.render()
        self.assertNotIn("main_view", roots)
        tab = roots["command_tab"]
        nav = find_ui(tab, key="workspace-tabs")
        self.assertEqual(nav["selected"], "members")
        self.assertEqual([item["label"] for item in nav["options"]], ["全部成员", "群聊设置", "历史会话", "协作画布"])
        self.assertIsNone(self.plugin.pending_tab_section)
        self.click(tab, "edit_member", slot="command_tab")
        editor = find_ui(self.render()["command_tab"], key="panel-member-form")
        self.action(find_ui(editor, key="mf_role_prompt")["action_id"], slot="command_tab", value="新角色草稿")
        for _ in range(2):
            self.slot_visible("command_tab", True)
            self.surface("view_options", "tab")
            tab = self.render()["command_tab"]
            self.assertEqual(find_ui(tab, key="mf_role_prompt")["value"], "新角色草稿")
        for section, key in [("settings", "gs_workspace"), ("history", "history-list"), ("canvas", ui.QUICK_KEY)]:
            self.click(tab, "switch_tab", slot="command_tab", value=section)
            tab = self.render()["command_tab"]
            find_ui(tab, key=key)
        self.click(tab, "return_to_panel", slot="command_tab")
        request, = self.frames()
        self.assertEqual(request["params"], {"entry_id": "view_options", "mode": "panel", "open": True})
        self.slot_visible("command_tab", False)
        self.slot_visible("right_panel", True)
        self.action("select_member", slot="right_panel", member_id=member["id"])
        detail = find_ui(self.render()["right_panel"], key="canvas-detail")
        self.click(find_ui(detail, icon="pencil"), "edit_member", slot="right_panel")
        self.assertEqual(self.plugin.pending_tab_section, "members")
        self.slot_visible("command_tab", True)
        tab = self.render()["command_tab"]
        self.assertEqual(find_ui(tab, key="mf_display_name")["value"], "开发")
        self.slot_visible("command_tab", False)
        self.slot_visible("command_tab", True)
        canvas = self.render()["command_tab"]
        find_ui(canvas, key="canvas-full")
        self.click(canvas, "open_group_workspace", slot="command_tab")
        find_ui(self.render()["command_tab"], key="members")

    def test_speeches_and_session_actions_follow_slot_or_aggregate_without_guessing(self):
        store = self.plugin.store
        group = store.create_group("协作", "ws")
        gid = group["id"]
        mid = store.add_member(gid, "开发", "runner", max_concurrency=3)["id"]
        store.append_message(gid, "member", "开发-1", "旧话题", sender_id=mid, instance_slot=1)
        store.create_topic(gid)
        for slot in (1, 2):
            instance = store.get_or_create_instance(mid, slot)
            sid = f"slot-{slot}"
            store.update_instance(instance["id"], session_id=sid)
            self.plugin.sessions[sid] = {"id": sid, "status": "idle" if slot == 1 else "running",
                                         "usage": {"context": {"window_tokens": 100, "used_tokens": slot * 30}}}
            store.append_message(gid, "member", f"开发-{slot}", f"槽位正文{slot}", sender_id=mid,
                                 instance_slot=slot, session_id=sid, images=[PNG] if slot == 2 else [])
        self.plugin.select_group(gid)
        self.action("select_member", slot="right_panel", member_id=mid)
        panel = self.render()["right_panel"]
        speeches = find_ui(panel, key="member-speeches")
        find_ui(speeches, label="2 条")
        find_ui(speeches, value="[图片] 槽位正文2")
        self.assertNotIn("旧话题", json.dumps(speeches, ensure_ascii=False))
        detail = find_ui(panel, key="canvas-detail")
        jump = find_ui(detail, action_id="open_session")
        self.assertTrue(jump["disabled"])
        self.assertIsNone(jump["payload"]["session_id"])
        self.assertEqual(jump["tooltip"], "请选择画布中的具体槽位查看对应原会话")
        self.assertNotIn("instance_slot", find_ui(detail, action_id="stop_member")["payload"])
        for index, action in ((2, "stop_member"), (1, "reset_member")):
            self.action("select_member", slot="right_panel", member_id=mid, instance_slot=index)
            panel = self.render()["right_panel"]
            speeches = find_ui(panel, key="member-speeches")
            find_ui(speeches, label="1 条")
            self.assertNotIn(f"槽位正文{3-index}", json.dumps(speeches, ensure_ascii=False))
            detail = find_ui(panel, key="canvas-detail")
            self.assertEqual(find_ui(detail, action_id=action)["payload"]["instance_slot"], index)
            self.assertEqual(find_ui(detail, kind="chart")["items"][0]["value"], .3 * index)
            self.assertEqual(find_ui(detail, action_id="open_session")["payload"]["session_id"], f"slot-{index}")
        with patch.object(self.plugin.orchestrator, "sync_session_options") as sync:
            self.click(detail, "open_session", slot="right_panel")
            self.assertEqual(self.frames(), [])
            self.assertEqual(sync.call_args.args[0], "slot-1")
            sync.call_args.args[1]()
        jump, = self.frames()
        self.assertEqual((jump["method"], jump["params"]), ("app.navigate", {"view": "command", "session_id": "slot-1"}))
        del self.plugin.sessions["slot-2"]
        self.action("select_member", slot="right_panel", member_id=mid)
        jump = find_ui(self.render()["right_panel"], action_id="open_session")
        self.assertFalse(jump["disabled"])
        self.assertEqual(jump["payload"]["session_id"], "slot-1")
        self.action("select_member", slot="right_panel", member_id=mid, instance_slot=3)
        store.update_member(mid, max_concurrency=2)
        self.plugin.group_changed(gid)
        self.render()
        self.assertIsNone(self.plugin.selected_member)
        self.action("select_member", slot="right_panel", member_id=mid)
        store.remove_member(mid)
        self.plugin.group_changed(gid)
        self.render()
        self.assertIsNone(self.plugin.selected_member)

    def test_speech_jump_in_loaded_page_repeats_and_preserves_highlight_on_patch(self):
        store = self.plugin.store
        group = store.create_group("定位", "ws")
        gid = group["id"]
        mid = store.add_member(gid, "规划", "runner", is_lead=True)["id"]
        foreign = store.append_message(gid, "member", "规划", "旧话题", sender_id=mid)
        topic = store.create_topic(gid)["id"]
        store.append_message(gid, "user", "你", "问题")
        target = store.append_message(gid, "member", "规划", "起始", sender_id=mid, status="streaming")
        msg_id = target["id"]
        self.plugin.select_group(gid)
        self.action("select_member", slot="right_panel", member_id=mid)
        roots = self.render()
        timeline = find_ui(roots["main_view"], kind="chat_timeline")
        self.assertNotIn("scroll_to_item", timeline)
        self.action("jump_to_message", slot="right_panel", msg_id=foreign["id"])
        self.assertIsNone(self.plugin.highlighted_msg_id)
        for revision in (1, 2):
            self.click(roots["right_panel"], "jump_to_message", slot="right_panel")
            updated = find_ui(self.render()["main_view"], kind="chat_timeline")
            self.assertEqual(updated["anchor_key"], timeline["anchor_key"])
            self.assertEqual(updated["scroll_to_item"], f"msg-{msg_id}")
            self.assertEqual(updated["scroll_to_revision"], revision)
            self.assertEqual([n["key"] for n in updated["items"] if n.get("highlighted")], [f"msg-{msg_id}"])
        store.append_message_delta(msg_id, "增量")
        self.plugin.message_changed(gid, msg_id)
        self.plugin.flush_render()
        frame, = self.frames()
        self.assertEqual(frame["method"], "ui.render_patch")
        self.assertTrue(frame["params"]["node"]["highlighted"])
        self.reply(frame, {})
        for action in ("load_earlier", "load_latest", "send"):
            self.action("jump_to_message", slot="right_panel", msg_id=msg_id)
            self.action(action, group_id=gid, topic_id=topic, value="继续")
            updated = find_ui(self.render()["main_view"], kind="chat_timeline")
            self.assertNotIn("scroll_to_item", updated)
            self.assertNotIn("scroll_to_revision", updated)
            self.assertFalse(any("highlighted" in n for n in updated["items"]))
            self.assertIsNone(self.plugin.highlighted_msg_id)

    @patch("main.PAGE_CONTENT_BYTES", 96)
    def test_full_canvas_jump_pins_history_before_close_and_restores_page_without_rejump(self):
        store = self.plugin.store
        group = store.create_group("历史定位", "ws")
        gid, tid = group["id"], group["topic_id"]
        mid = store.add_member(gid, "执行", "runner")["id"]
        store.append_message(gid, "user", "你", "之前" * 100)
        left = store.append_message(gid, "user", "你", "左")
        target = store.append_message(gid, "member", "执行", "重要" * 12, sender_id=mid)
        right = store.append_message(gid, "member", "其他成员", "右", status="streaming")
        store.append_message(gid, "user", "你", "之后" * 100)
        for i in range(12):
            store.append_message(gid, "user", "你", str(i))
        self.plugin.select_group(gid)
        self.render()
        self.slot_visible("main_view", False)
        self.slot_visible("right_panel", False)
        self.slot_visible("command_tab", True)
        self.action("select_member", slot="command_tab", member_id=mid)
        tab = self.render()["command_tab"]
        msg_id = target["id"]
        speech = find_ui(tab, key=f"speech-{msg_id}")
        self.click(speech, "jump_to_message", slot="command_tab")
        close, = self.frames()
        self.assertEqual((close["method"], close["params"]),
                         ("ui.set_surface", {"open": False, "mode": "tab", "entry_id": "view_options"}))
        self.assertEqual(self.plugin.before_id, right["id"] + 1)
        self.assertEqual(self.plugin.scroll_to_item, f"msg-{msg_id}")
        self.assertGreater(self.plugin.reading_revision, 0)
        self.slot_visible("command_tab", False)
        self.slot_visible("main_view", True)
        timeline = find_ui(self.render()["main_view"], kind="chat_timeline")
        self.assertEqual([n["key"] for n in timeline["items"] if n["kind"] == "chat_message"],
                         [f"msg-{m['id']}" for m in (left, target, right)])
        self.assertEqual(find_ui(timeline, action_id="load_earlier")["label"], "加载更早的消息（剩余 1 条）")
        find_ui(timeline, action_id="load_latest")
        self.assertTrue(find_ui(timeline, key=f"msg-{msg_id}")["highlighted"])
        store.append_message(gid, "user", "你", "新消息")
        store.append_message_delta(right["id"], "增长" * 100)
        self.plugin.group_changed(gid)
        refreshed = find_ui(self.render()["main_view"], kind="chat_timeline")
        self.assertEqual(refreshed["scroll_to_revision"], timeline["scroll_to_revision"])
        self.assertTrue(find_ui(refreshed, key=f"msg-{msg_id}")["highlighted"])
        self.assertFalse(any(n.get("text") == "新消息" for n in walk_ui(refreshed)))
        self.plugin.select_group(gid, store.create_topic(gid)["id"])
        self.render()
        self.plugin.select_group(gid, tid)
        restored = find_ui(self.render()["main_view"], kind="chat_timeline")
        self.assertEqual(restored["anchor_key"], timeline["anchor_key"])
        self.assertNotIn("scroll_to_item", restored)
        self.assertNotIn("highlighted", find_ui(restored, key=f"msg-{msg_id}"))
        self.click(restored, "load_latest")
        latest = find_ui(self.render()["main_view"], kind="chat_timeline")
        find_ui(latest, text="新消息")
        self.assertNotIn("scroll_to_item", latest)

    @patch("main.PAGE_CONTENT_BYTES", 64)
    def test_oversized_speech_retains_full_body_and_exact_later_boundary(self):
        store = self.plugin.store
        gid = store.create_group("超长消息", "ws")["id"]
        mid = store.add_member(gid, "开发", "runner")["id"]
        msg = store.append_message(gid, "member", "开发", "长" * 300, sender_id=mid)
        self.plugin.select_group(gid)
        self.action("jump_to_message", slot="right_panel", msg_id=msg["id"])
        timeline = find_ui(self.render()["main_view"], kind="chat_timeline")
        self.assertEqual(timeline["footer"], [])
        self.assertEqual(find_ui(timeline, key="body")["text"], msg["content"])
        store.append_message(gid, "user", "你", "新增")
        self.plugin.group_changed(gid)
        timeline = find_ui(self.render()["main_view"], kind="chat_timeline")
        find_ui(timeline, action_id="load_latest")
        self.assertTrue(find_ui(timeline, key=f"msg-{msg['id']}")["highlighted"])

    def test_canvas_focus_does_not_address_implicit_main_or_quick_sends(self):
        store = self.plugin.store
        group = store.create_group("路由", "ws")
        gid, tid = group["id"], group["topic_id"]
        lead = store.add_member(gid, "规划", "runner", is_lead=True)
        worker = store.add_member(gid, "开发", "runner", max_concurrency=2)
        store.update_member(lead["id"], session_id="lead")
        self.plugin.sessions["lead"] = {"id": "lead", "status": "running"}
        self.plugin.select_group(gid)
        self.slot_visible("command_tab", True)
        self.action("select_member", slot="command_tab", member_id=worker["id"], instance_slot=2)
        roots = self.render()
        for slot, key, action, text_key in (("command_tab", "canvas-send", "canvas_send", ui.QUICK_KEY),
                                            ("main_view", "composer-send", "send", ui.COMPOSER_KEY)):
            button = find_ui(roots[slot], key=key)
            self.assertEqual(button["payload"]["delivery_mode"], "steer")
            self.click(button, action, slot=slot, inputs={text_key: "继续"})
            request = next(f for f in self.frames() if f.get("method") == "core.submit_follow_up")
            self.assertEqual(request["params"]["session_id"], "lead")
            self.reply(request, {"outcome": "queued", "queued_id": f"queued-{slot}"})
            roots = self.render()
        self.assertEqual([m["content"] for m in store.list_messages(gid, topic_id=tid) if m["sender_type"] == "user"],
                         ["继续", "继续"])

    def test_management_jump_keeps_form_and_settings_when_switching_canvas(self):
        group = self.plugin.store.create_group("管理", "ws")
        self.plugin.select_group(group["id"])
        self.render()
        self.action("add_member", group_id=group["id"])
        request, = self.frames()
        self.assertEqual(request["params"], {"entry_id": "view_options", "open": True, "mode": "tab"})
        self.reply(request, {})
        self.slot_visible("command_tab", True)
        panel = self.render()["command_tab"]
        for key, value in (("mf_display_name", "测试"), ("mf_role_prompt", "独立角色说明")):
            field = find_ui(panel, key=key)
            self.assertTrue(field["emit_on_change"])
            self.action(field["action_id"], slot="command_tab", value=value)
        self.switch_tab("canvas")
        self.switch_tab("members")
        restored = self.render()["command_tab"]
        self.assertEqual(find_ui(restored, key="mf_display_name")["value"], "测试")
        self.assertEqual(find_ui(restored, key="mf_role_prompt")["value"], "独立角色说明")
        self.click(restored, "cancel_member_form", slot="command_tab")
        self.switch_tab("settings")
        settings = self.render()["command_tab"]
        field = find_ui(settings, key="gs_context_warn_percent")
        self.action(field["action_id"], slot="command_tab", value="82")
        self.switch_tab("canvas")
        self.switch_tab("members")
        self.switch_tab("settings")
        self.assertEqual(find_ui(self.render()["command_tab"], key="gs_context_warn_percent")["value"], "82")

    def test_narrow_window_layout_opacity_and_form_labels(self):
        group = self.plugin.store.create_group("窄窗验收", "ws")
        gid = group["id"]
        members = [
            self.plugin.store.add_member(gid, f"成员{i}", "runner", is_lead=(i == 0))
            for i in range(6)
        ]
        # 1. 全宽画布宽度收敛、去掉 align=center 负向裁切外壳、右侧详情列 288、非关联节点/连线透明度提升
        self.assertEqual(ui._wide_canvas_metrics(3), (380, 330))
        self.assertEqual(ui._wide_canvas_metrics(5), (440, 356))
        self.assertEqual(ui._wide_canvas_metrics(8), (496, 384))
        self.assertEqual(ui._wide_canvas_metrics(9), (620, 420))
        events = [
            {
                "id": 1, "sender_type": "member", "sender_id": members[0]["id"],
                "instance_slot": None, "mentions": ["成员1"], "reply_member": None, "reply_slot": None,
            },
            {
                "id": 2, "sender_type": "member", "sender_id": members[2]["id"],
                "instance_slot": None, "mentions": ["成员3"], "reply_member": None, "reply_slot": None,
            },
        ]
        view = ui.build_view_options(
            group, members, {}, events, (members[0]["id"], None),
            surface="command_tab", threshold=70, runners=self.plugin.runners,
        )
        stage_col = find_ui(view, key="canvas-stage")["children"][0]
        self.assertEqual(stage_col["node_style"]["min_width"], 0)
        self.assertFalse(any(
            child.get("kind") == "box" and child.get("align") == "center"
            for child in stage_col["children"]
        ))
        self.assertEqual(find_ui(view, key="collaboration-canvas")["node_style"]["width"], 496)
        inspector_box = next(
            node for node in walk_ui(view)
            if node.get("kind") == "box"
            and any(child.get("key") == "canvas-inspector" for child in node.get("children", []))
        )
        self.assertEqual(inspector_box["node_style"]["width"], 288)
        self.assertEqual(find_ui(view, key=f"select-member-{members[3]['id']}")["node_style"]["opacity"], .5)
        self.assertEqual(find_ui(view, key=f"select-member-{members[0]['id']}")["node_style"].get("opacity"), None)
        links = find_ui(view, key="canvas-links-0")["commands"]
        dimmed_links = [cmd["opacity"] for cmd in links if cmd["kind"] == "polyline" and cmd["opacity"] < .8]
        self.assertTrue(dimmed_links and all(op == .34 for op in dimmed_links))

        # 2. 全部成员/模版编辑态改为专注限宽视图（不与卡片网格并排），卡片带 min_width: 0
        self.plugin.select_group(gid)
        self.action("open_group_workspace", slot="right_panel")
        self.slot_visible("command_tab", True)
        members_view = self.render()["command_tab"]
        find_ui(members_view, key="members-cards")
        self.assertEqual(find_ui(members_view, key=f"panel-member-{members[0]['id']}")["node_style"]["min_width"], 0)
        self.click(members_view, "edit_member", slot="command_tab")
        editing = self.render()["command_tab"]
        self.assertFalse(any(n.get("key") == "members-cards" for n in walk_ui(editing)))
        editor_wrap = next(
            node for node in walk_ui(editing)
            if node.get("kind") == "box" and node.get("max_width") == 680
        )
        self.assertEqual(editor_wrap["node_style"]["min_width"], 0)
        self.assertEqual(find_ui(editing, action_id="cancel_member_form")["label"], "返回全部成员")
        self.assertNotIn("label", find_ui(editing, key="mf_display_name"))

        # 3. 群聊设置内层 textarea 移除重复 label
        self.switch_tab("settings")
        settings = self.render()["command_tab"]
        self.assertNotIn("label", find_ui(settings, key="gs_name"))

        # 4. 模版编辑态同样切换为专注限宽视图且移除重复 label
        self.action("open_member_templates", group_id=gid)
        self.action("add_member_template", slot="command_tab")
        tpl = self.render()["command_tab"]
        self.assertFalse(any(n.get("key") == "templates-cards" for n in walk_ui(tpl)))
        self.assertEqual(find_ui(tpl, action_id="cancel_template_form")["label"], "返回模版列表")
        self.assertNotIn("label", find_ui(tpl, key="mf_display_name"))

    def test_empty_stream_detail_follows_turn_and_control_state(self):
        group = self.plugin.store.create_group("消息", "ws")
        msg = self.plugin.store.append_message(group["id"], "member", "执行", " \t\n", status="streaming")
        for turn, state, hint, expected in (
            (False, {}, None, "正在思考…"),
            (False, {}, "读取\n配置", "› 读取 配置"),
            (True, {}, "运行工具", "正在思考…"),
            (True, {}, "排队中", "排队中，等待当前轮次完成…"),
            (True, {"status": "waiting", "status_hint": "待回答"}, None, "待回答"),
            (False, {"status": "waiting"}, None, "等待确认…"),
        ):
            source = {"request_id": "req", "session_id": "session"} if turn else {}
            card = ui.build_message_card({**msg, **source, "tool_hint": hint}, member_state=state)
            self.assertNotIn("content", card)
            self.assertEqual(find_ui(card, kind="status")["detail"], expected)
            self.assertEqual("source_turn" in card, turn)
        card = ui.build_message_card({**msg, "content": "  正文\n", "tool_hint": "排队中"})
        self.assertEqual(find_ui(card, key="body")["text"], "  正文\n")
        self.assertFalse(any(b["kind"] == "status" for b in card["blocks"]))

    def test_surface_toggle_uses_current_viewport_and_aggregate_slot_close(self):
        self.slot_visible("command_tab", True)
        self.surface("view_options", "tab")
        self.surface("view_options", "tab", False)
        self.assertEqual(self.plugin.tab_section, "canvas")
        for mode in ("card", "panel", "tab"):
            self.action("view_options", slot="header_tools")
            state, = self.frames()
            self.reply(state, {"right_surface": {"plugin_id": "agent-group", "entry_id": "view_options",
                                                 "mode": mode, "visible": True}})
            request, = self.frames()
            self.assertEqual(request["params"], {"entry_id": "view_options", "mode": mode, "open": False})
            self.reply(request, {})
        self.slot_visible("command_tab", False)
        self.assertNotIn("command_tab", self.plugin.surfaces)

    def test_canvas_reset_distinguishes_one_slot_from_all_bound_slots(self):
        store = self.plugin.store
        group = store.create_group("并发重置", "ws")
        gid, topic = group["id"], group["topic_id"]
        member = store.add_member(gid, "设计师", "runner", max_concurrency=3)
        mid = member["id"]
        for slot in (1, 2):
            instance = store.get_or_create_instance(mid, slot)
            store.update_instance(instance["id"], session_id=f"slot-{slot}")
        store.append_message(gid, "user", "你", "开始")
        self.plugin.select_group(gid)
        self.surface("view_options", "panel")
        for suffix, label, slots in (("#2", "槽位 2", [2]), ("", "设计", [1, 2])):
            node = find_ui(self.render()["right_panel"], key=f"select-member-{mid}{suffix}")
            self.click(node, "select_member", slot="right_panel")
            detail = find_ui(self.render()["right_panel"], key="canvas-detail")
            find_ui(detail, kind="badge", label=label)
            with patch.object(self.plugin.orchestrator, "reset_member") as reset:
                self.click(detail, "reset_member", slot="right_panel")
                self.assertEqual([(item.args, item.kwargs) for item in reset.call_args_list],
                                 [((mid, index), {"topic_id": topic}) for index in slots])
            self.click(detail, "clear_selection", slot="right_panel")

    def test_canvas_reset_slot_keeps_history_link_but_cannot_reset_again(self):
        store = self.plugin.store
        gid = store.create_group("重置后回看", "ws")["id"]
        mid = store.add_member(gid, "执行者", "runner", max_concurrency=2)["id"]
        for slot in (1, 2):
            session_id = f"slot-{slot}"
            instance = store.get_or_create_instance(mid, slot)
            store.update_instance(instance["id"], session_id=session_id)
            self.plugin.sessions[session_id] = {"id": session_id, "status": "idle"}
            store.append_message(gid, "member", f"执行者-{slot}", "已完成", sender_id=mid,
                                 instance_slot=slot, session_id=session_id)
        self.plugin.select_group(gid)
        self.surface("view_options", "panel")
        node = find_ui(self.render()["right_panel"], key=f"select-member-{mid}#1")
        self.click(node, "select_member", slot="right_panel")
        detail = find_ui(self.render()["right_panel"], key="canvas-detail")
        self.click(detail, "reset_member", slot="right_panel")
        prompt, = [frame for frame in self.frames() if frame.get("method") == "core.send_prompt"]
        self.assertEqual(prompt["params"]["session_id"], "slot-1")
        self.reply(prompt, {"request_id": "reset"})
        for kind in ({"type": "assistant_delta", "text": "交接摘要"}, {"type": "completed"}):
            self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
                "session_id": "slot-1", "request_id": "reset", "kind": kind,
            }}})
        self.assertIsNone(store.get_execution(mid, 1)["session_id"])
        panel = self.render()["right_panel"]
        updated = find_ui(panel, key="canvas-detail")
        self.assertTrue(find_ui(updated, action_id="reset_member")["disabled"])
        # 重放重置前的按钮动作也不能再提交摘要或弹出「成员还没有会话」。
        self.click(detail, "reset_member", slot="right_panel")
        self.assertEqual(self.frames(), [])
        self.click(updated, "open_session", slot="right_panel")
        jump, = self.frames()
        self.assertEqual((jump["method"], jump["params"]["session_id"]), ("app.navigate", "slot-1"))

        self.click(find_ui(panel, key=f"select-member-{mid}"), "select_member", slot="right_panel")
        aggregate = find_ui(self.render()["right_panel"], key="canvas-detail")
        self.assertFalse(find_ui(aggregate, action_id="reset_member")["disabled"])
        self.assertTrue(find_ui(aggregate, action_id="open_session")["disabled"])
        store.reset_instance_session(mid, 2, "交接摘要", 0)
        self.plugin.group_changed(gid)
        aggregate = find_ui(self.render()["right_panel"], key="canvas-detail")
        self.assertTrue(find_ui(aggregate, action_id="reset_member")["disabled"])

    def test_header_entries_keep_panel_mode_when_other_plugin_owns_right_panel(self):
        store = self.plugin.store
        group_id = store.create_group("协作组", "ws")["id"]
        store.add_member(group_id, "成员", "runner")
        self.plugin.select_group(group_id)
        self.slot_visible("right_panel", True)
        header = self.render()["header_tools"]

        # 外部插件（如 review-fixture）接管右侧 Panel，群聊自身 right_panel 卸载。
        self.slot_visible("right_panel", False)
        self.surface("view_options", "panel", False)
        self.render()

        self.click(header, "view_options", slot="header_tools")
        state_request, = self.frames()
        self.assertEqual(state_request["method"], "app.get_state")
        self.reply(state_request, {
            "right_surface": {
                "plugin_id": "review-fixture", "entry_id": "diff",
                "mode": "panel", "visible": True,
            },
        })
        request, = self.frames()
        self.assertEqual((request["method"], request["params"]),
                         ("ui.set_surface", {"entry_id": "view_options", "open": True, "mode": "panel"}))
        self.reply(request, {})

        # 对方是浮卡或已关闭，默认使用花名册。
        for surface in (
            None,
            {"plugin_id": "review-fixture", "entry_id": "diff", "mode": "card", "visible": True},
            {"plugin_id": "review-fixture", "entry_id": "diff", "mode": "panel", "visible": False},
        ):
            self.click(header, "view_options", slot="header_tools")
            state_request, = self.frames()
            self.assertEqual(state_request["method"], "app.get_state")
            self.reply(state_request, {"right_surface": surface})
            request, = self.frames()
            self.assertEqual((request["method"], request["params"]),
                             ("ui.set_surface", {"entry_id": "view_options", "open": True, "mode": "card"}))
            self.reply(request, {})

    def test_reorder_topics_validates_drag_and_only_refreshes_tabs(self):
        store = self.plugin.store
        group = store.create_group("研发", "ws")
        gid, first = group["id"], group["topic_id"]
        second = store.create_topic(gid)["id"]
        third = store.create_topic(gid)["id"]
        other = store.create_group("其他群", "ws")["topic_id"]
        self.plugin.select_group(gid, second)
        self.plugin.composer_draft = "保留输入"
        strip = find_ui(self.render()["main_header"], kind="tab_strip")
        ids = [second, third, first]
        self.action(strip["reorder_action_id"], slot="main_header", id=first, target_id=third, ids=ids)
        roots = self.render()
        self.assertEqual(set(roots), {"main_header"})
        tabs = find_ui(roots["main_header"], kind="tab_strip")
        self.assertEqual([t["id"] for t in tabs["items"]], ids)
        self.assertEqual(tabs["active_id"], second)
        self.assertEqual(self.plugin.composer_draft, "保留输入")
        with closing(Store(self.directory.name)) as reopened:
            self.assertEqual([t["id"] for t in reopened.list_topics(gid, status="active")], ids)
        for invalid in [[first, first, second], [third, second], [third, other, first], [None]]:
            self.action("reorder_topics", slot="main_header", id=third, target_id=second, ids=invalid)
            self.assertEqual(self.frames()[0]["event"], "app.toast")
            self.assertEqual([t["id"] for t in store.list_topics(gid, status="active")], ids)

    def test_pending_decisions_stay_in_their_page_before_later_and_pinned_messages(self):
        store = self.plugin.store
        group = store.create_group("方案", "ws")
        gid, tid = group["id"], group["topic_id"]
        lead = store.add_member(gid, "规划者", "runner", is_lead=True)
        dev = store.add_member(gid, "执行者", "runner")
        group = store.get_group(gid)
        members = store.list_members(gid, topic_id=tid)
        first = store.append_message(gid, "user", "你", "开始")
        second = store.append_message(gid, "user", "你", "新消息")
        stream = store.append_message(gid, "member", "执行者", "生成中", sender_id=dev["id"], status="streaming")
        first["created_at_ms"], second["created_at_ms"], stream["created_at_ms"] = 100, 300, 400
        pending = []
        for timestamp, member in [(50, lead), (100, dev), (200, lead)]:
            with patch("store.now_ms", return_value=timestamp):
                pending.append(store.create_decision(
                    gid, tid, str(timestamp), member["id"], member["display_name"], "选择方案", "",
                    [{"id": "a", "label": "方案一", "recommended": False, "description": ""}],
                    decision_id=str(timestamp),
                ))

        def keys(messages, **kwargs):
            root = ui.build_main_view(group, members, messages, decisions=pending, **kwargs)
            return [node["key"] for node in find_ui(root, key="chat_scroll")["items"]
                    if not node["key"].startswith("date-")]

        a, b, live = [f"msg-{m['id']}" for m in (first, second, stream)]
        self.assertEqual(keys([first, second, stream]), [
            "decision-50", a, "decision-100", "decision-200", b, live,
        ])
        self.assertEqual(keys([second, stream], earlier_count=1), [b, live])
        self.assertEqual(keys([first], has_later=True), ["decision-50", a, "decision-100"])
        self.assertEqual(keys([first, second], earlier_count=1, has_later=True),
                         [a, "decision-100", "decision-200", b])
        pinned = keys([first, second], pinned_streaming=[stream])
        self.assertEqual(pinned[:-2], ["decision-50", a, "decision-100", "decision-200", b, "pinned-streaming-banner"])
        self.assertEqual(pinned[-1], live)

    def test_desktop_decision_confirm_dispatches_once_and_dismiss_releases_capacity(self):
        store = self.plugin.store
        group = store.create_group("决策", "ws")
        gid, tid = group["id"], group["topic_id"]
        store.add_member(gid, "规划者", "runner", is_lead=True)
        self.plugin.select_group(gid, tid)
        self.render()

        def request(title):
            return mcp.call_tool(self.plugin, {
                "tool_name": "request_user_decision", "caller": "runner", "caller_target": "runners",
                "arguments": {"group_id": gid, "topic_id": tid, "title": title, "summary": "",
                              "options": [{"id": "a", "label": "灰度"}, {"id": "b", "label": "全量"}]},
            })["structured_content"]["decision_id"]

        first, second, third = [request(title) for title in ("范围", "发布", "平台")]
        with self.assertRaisesRegex(ValueError, "上限"):
            request("策略")
        view = self.render()["main_view"]
        ignored = find_ui(view, key="decision-" + first)
        self.click(ignored, "dismiss_decision")
        self.click(ignored, "dismiss_decision")
        self.assertEqual(store.get_decision(first)["status"], "cancelled")
        self.assertEqual(store.count_pending_decisions(gid, tid), 2)
        self.assertEqual(store.list_messages(gid), [])
        self.assertFalse(any(n.get("key") == "decision-" + first for n in walk_ui(self.render()["main_view"])))
        request("策略")
        self.assertEqual(store.count_pending_decisions(gid, tid), 3)

        card = find_ui(self.render()["main_view"], key="decision-" + second)
        self.assertTrue(find_ui(card, action_id="confirm_decision")["disabled"])
        self.click(card, "preview_decision", option_id="b")
        card = find_ui(self.render()["main_view"], key="decision-" + second)
        self.click(card, "confirm_decision")
        self.click(card, "confirm_decision")
        self.assertFalse(store.cancel_decision(gid, second))
        resolved = store.get_decision(second)
        self.assertEqual((resolved["status"], resolved["resolved_by"]), ("resolved", "desktop"))
        self.assertEqual(resolved["resolution"]["selected_option_id"], "b")
        self.assertEqual(store.get_decision(third)["status"], "pending")
        created, = [frame for frame in self.frames() if frame.get("method") == "core.create_session"]
        self.reply(created, {"id": "lead-session"})
        prompt, = [f["params"]["prompt"] for f in self.frames() if f.get("method") == "core.send_prompt"]
        self.assertIn(f"@规划者 [决策已拍板 decision_id={second}] 发布", prompt)
        self.assertIn("选择：全量（b）", prompt)
        again = mcp.call_tool(self.plugin, {
            "tool_name": "resolve_user_decision", "caller": "bot", "caller_target": "bots",
            "arguments": {"group_id": gid, "decision_id": second, "selected_option_id": "a"},
        })["structured_content"]
        self.assertTrue(again["already_resolved"])
        self.assertEqual(again["resolved_by"], "desktop")
        self.assertEqual(len(store.list_messages(gid, include_streaming=False)), 1)

    def test_pending_decision_preview_is_topic_local_and_does_not_submit(self):
        group = self.plugin.store.create_group("设计", "ws")
        gid, tid = group["id"], group["topic_id"]
        other = self.plugin.store.create_topic(gid)["id"]
        self.plugin.select_group(gid, tid)
        self.render()
        decision = mcp.call_tool(self.plugin, {
            "tool_name": "request_user_decision", "caller": "runner", "caller_target": "runners",
            "arguments": {"group_id": gid, "topic_id": tid, "title": "发布方案", "summary": "确认范围",
                          "options": [{"id": "first", "label": "灰度", "recommended": True}]},
        })["structured_content"]
        key = "decision-" + decision["decision_id"]
        card = find_ui(self.render()["main_view"], key=key)
        self.assertIn("gradient", card["node_style"])
        find_ui(card, label="推荐")
        self.click(card, "preview_decision")
        find_ui(find_ui(self.render()["main_view"], key=key), label="已预选")
        self.plugin.select_group(gid, other)
        self.assertFalse(any(n.get("key") == key for n in walk_ui(self.render()["main_view"])))
        # list_pending_decisions / resolve_user_decision 仍正常生效。
        pending = mcp.call_tool(self.plugin, {
            "tool_name": "list_pending_decisions", "caller": "bot", "caller_target": "bots",
            "arguments": {"group_id": gid, "topic_id": tid},
        })["structured_content"]["decisions"]
        self.assertEqual([item["decision_id"] for item in pending], [decision["decision_id"]])
        mcp.call_tool(self.plugin, {
            "tool_name": "resolve_user_decision", "caller": "bot", "caller_target": "bots",
            "arguments": {"group_id": gid, "decision_id": decision["decision_id"], "selected_option_id": "first"},
        })
        remaining = mcp.call_tool(self.plugin, {
            "tool_name": "list_pending_decisions", "caller": "bot", "caller_target": "bots",
            "arguments": {"group_id": gid, "topic_id": tid},
        })["structured_content"]["decisions"]
        self.assertEqual(remaining, [])
        self.plugin.select_group(gid, tid)
        self.assertFalse(any(n.get("key") == key for n in walk_ui(self.render()["main_view"])))

    def test_member_overview_tracks_host_popover_visibility(self):
        group = self.plugin.store.create_group("协作组", "ws")
        self.plugin.select_group(group["id"])
        self.slot_visible("right_panel", False)
        header = self.render()["header_tools"]
        buttons = header["children"]
        self.assertNotIn("open_history", {node.get("action_id") for node in walk_ui(header)})
        context, overview = buttons
        self.assertEqual(context, {"kind": "context_actions"})
        self.assertEqual(overview["key"], "member-overview")
        self.assertTrue(overview["popover_trigger"] and overview["right_panel_trigger"])
        find_ui(overview, value="0 成员")
        self.click(overview, "view_options", slot="header_tools")
        state_request, = self.frames()
        self.assertEqual(state_request["method"], "app.get_state")
        self.reply(state_request, {"right_surface": None})
        request, = self.frames()
        self.assertEqual(request["method"], "ui.set_surface")
        self.assertEqual(request["params"], {"open": True, "entry_id": "view_options", "mode": "card"})
        self.reply(request, {})

        self.slot_visible("popover", True)
        roots = self.render()
        self.assertNotIn("main_view", roots)
        self.assertEqual(find_ui(roots["header_tools"], action_id="view_options")["node_style"]["border_color"], "$accent")
        find_ui(roots["popover"], action_id="add_member")
        self.plugin.handle_frame({"event": "ui.action", "params": {
            "action_id": "view_options", "source": "header_action", "slot": "popover",
        }})
        self.assertIn("popover", self.render())

        self.action("view_options", slot="header_tools")
        state, = self.frames()
        self.reply(state, {"right_surface": {"plugin_id": "agent-group", "mode": "card", "visible": True}})
        request, = self.frames()
        self.assertEqual(request["method"], "ui.set_surface")
        self.assertEqual(request["params"], {"open": False, "entry_id": "view_options", "mode": "card"})
        self.reply(request, {})
        self.slot_visible("popover", False)
        roots = self.render()
        self.assertNotIn("popover", roots)
        self.assertEqual(find_ui(roots["header_tools"], action_id="view_options")["node_style"]["bg"], "$tint.soft")

    def test_main_header_refreshes_after_clearing_selected_group(self):
        group = self.plugin.store.create_group("研发", "ws")
        self.plugin.select_group(group["id"])
        self.assertEqual(self.render()["main_header"]["children"][0]["kind"], "tab_strip")
        self.plugin.select_group(None)
        roots = self.render()
        self.assertEqual(find_ui(roots["main_header"], value="智能体群聊")["style"], "title")
        self.assertFalse(any("action_id" in node for node in walk_ui(roots["main_header"])))
        self.assertEqual([node["action_id"] for node in walk_ui(roots["header_tools"]) if "action_id" in node],
                         ["view_options"])
        find_ui(find_ui(roots["header_tools"], key="member-overview"), value="0 成员")
        self.assertEqual(find_ui(roots["main_view"], value="还没有群聊")["style"], "title")

    def take_context(self):
        self.plugin.flush_render()
        contexts = []
        for frame in self.frames():
            if frame.get("method") == "app.set_view_context":
                contexts.append(frame["params"])
            if frame.get("method") in ("ui.render", "ui.set_badge", "app.set_view_context"):
                self.reply(frame, {"ok": True})
        return contexts

    def test_focus_tracks_groups_members_and_workspace_even_when_hidden(self):
        empty = {"workspace_id": None, "session_id": None, "runner_ids": []}
        self.assertEqual(self.initial_context, empty)
        store = self.plugin.store
        self.slot_visible("main_view", False)
        self.slot_visible("main_header", False)
        self.slot_visible("right_panel", False)
        self.plugin.handle_frame({"event": "core.workspace_changed", "params": {"workspaces": [
            {"id": "ws", "name": "工作区"}, {"id": "other", "name": "另一个工作区"},
        ]}})
        first = store.create_group("研发", "ws")["id"]
        second = store.create_group("测试", "other")["id"]
        lead = store.add_member(first, "规划", "runner", is_lead=True)
        store.update_member(lead["id"], session_id="lead")
        self.plugin.sessions["lead"] = {"id": "lead", "workspace_id": "ws"}
        store.add_member(first, "开发", "runner")
        worker = store.add_member(first, "验收", "other-runner")
        self.plugin.select_group(first)
        self.assertEqual(self.take_context(), [dict(empty, workspace_id="ws", runner_ids=["runner", "other-runner"])])
        self.plugin.group_changed()
        self.assertEqual(self.take_context(), [])
        self.plugin.apply_member_changes(first, worker, {"runner_id": "runner", "model": "model",
                                                       "thinking_level": "high"})
        self.assertEqual(self.take_context(), [dict(empty, workspace_id="ws", runner_ids=["runner"])])
        self.plugin.select_group(second)
        self.assertEqual(self.take_context(), [dict(empty, workspace_id="other")])
        self.plugin.handle_frame({"event": "core.workspace_changed", "params": {"workspaces": []}})
        self.assertEqual(self.take_context(), [empty])
        self.plugin.select_group(first)
        self.assertEqual(self.take_context(), [dict(empty, runner_ids=["runner"])])
        self.plugin.select_group(None)
        self.assertEqual(self.take_context(), [empty])

    def test_view_scope_isolated_by_topic_tracks_history_execution_and_images(self):
        store = self.plugin.store
        group = store.create_group("话题", "ws")
        gid = group["id"]
        worker = store.add_member(gid, "开发", "runner")
        store.update_execution(worker, session_id="active")
        store.append_message(gid, "user", "用户", "/tmp/ignored", session_id="history")
        other = store.create_topic(gid)
        store.append_message(gid, "user", "用户", session_id="other", topic_id=other["id"])

        def take_scope():
            self.plugin.flush_render()
            frame, = [f for f in self.frames() if f.get("method") == "app.set_view_scope"]
            return frame["params"]

        self.plugin.select_group(gid, group["topic_id"])
        self.assertEqual(take_scope(), {
            "workspace_id": "ws", "scope_id": "topic:" + group["topic_id"],
            "session_ids": ["active", "history"], "artifact_paths": [],
        })
        paths = []
        for _ in range(2):
            msg = store.append_message(gid, "user", "用户", images=[{"media_type": "image/png", "data_base64": "YQ=="}])
            paths.insert(0, str(Path(msg["images"][0]["path"]).resolve()))
        self.plugin.received(gid, group["topic_id"])
        self.assertEqual(take_scope()["artifact_paths"], paths)
        store.update_execution(store.get_member(worker["id"]), session_id="new")
        self.plugin.session_tags_changed()
        self.assertEqual(take_scope()["session_ids"], ["history", "new"])
        self.plugin.select_group(gid, other["id"])
        self.assertEqual(take_scope(), {
            "workspace_id": "ws", "scope_id": "topic:" + other["id"],
            "session_ids": ["other"], "artifact_paths": [],
        })

    def test_canvas_focus_keeps_topic_scope_and_no_session_context(self):
        store = self.plugin.store
        group = store.create_group("话题", "ws")
        worker = store.add_member(group["id"], "开发", "runner", max_concurrency=2)
        slot = store.get_or_create_instance(worker["id"], 1)
        store.update_instance(slot["id"], session_id="worker")
        self.plugin.sessions["worker"] = {"id": "worker", "workspace_id": "ws"}
        self.plugin.select_group(group["id"])
        context = {"workspace_id": "ws", "session_id": None, "runner_ids": ["runner"]}
        self.assertEqual(self.take_context(), [context])
        self.action("select_member", slot="popover", member_id=worker["id"])
        self.assertEqual(self.take_context(), [])
        self.action("select_member", slot="popover", member_id=worker["id"], instance_slot=1)
        self.assertEqual(self.take_context(), [])
        self.assertIsNone(self.plugin.view_context["session_id"])
        self.assertIn("worker", self.plugin.view_scope["session_ids"])
        other = store.create_topic(group["id"])
        self.plugin.select_group(group["id"], other["id"])
        self.assertEqual(self.take_context(), [])
        self.assertIsNone(self.plugin.selected_member)
        self.plugin.select_group(group["id"], group["topic_id"])
        self.assertEqual(self.take_context(), [])
        self.assertIsNone(self.plugin.selected_member)
        self.action("remove_member", slot="right_panel", member_id=worker["id"])
        dialog = next(f for f in self.frames() if f.get("method") == "ui.show_dialog")
        self.reply(dialog, {"submitted": True, "values": {}})
        self.assertEqual(self.take_context(), [dict(context, runner_ids=[])])

    def mcp_call(self, tool, caller="bot", **arguments):
        self.plugin.handle_frame({"id": "mcp-reply", "method": "mcp.call_tool", "params": {
            "tool_name": tool, "arguments": arguments, "caller": caller, "call_id": "call",
        }})
        frames = self.frames()
        reply = next(frame for frame in frames if frame.get("id") == "mcp-reply")
        self.assertTrue(reply["ok"], reply)
        return reply["result"]["structured_content"], frames

    def test_create_blank_group_and_add_then_edit_member_in_workspace(self):
        roots = self.render()
        self.assertTrue(any(node.get("action_id") == "new_group" for node in walk_ui(roots["main_view"])))
        self.assertIn("先在左侧选择一个群聊", json.dumps(roots["right_panel"], ensure_ascii=False))
        self.click(roots["left_sidebar"], "new_group", slot="left_sidebar")
        dialog = self.frames()[0]
        self.assertEqual(dialog["method"], "ui.show_dialog")
        self.assertEqual([field["key"] for field in dialog["params"]["fields"]],
                         ["name", "workspace_id"])
        self.reply(dialog, {"submitted": True, "values": {
            "name": "研发", "workspace_id": "ws",
        }})
        group_id = self.plugin.group_id
        self.assertEqual(self.plugin.store.get_group(group_id)["description"], "")
        self.assertEqual(self.plugin.store.list_members(group_id), [])
        created = self.frames()
        panel_request = next(frame for frame in created if frame.get("method") == "ui.set_surface")
        self.assertEqual(panel_request["params"], {"open": True, "entry_id": "view_options", "mode": "tab"})
        self.slot_visible("command_tab", True)
        self.reply(panel_request, {})
        self.assertIn(f"agent-group://group/{group_id}/summary",
                      {resource["uri"] for frame in created
                       if frame.get("method") == "mcp.register_resources"
                       for resource in frame["params"]["resources"]})
        self.plugin.handle_frame({"event": "core.runners_updated", "params": {
            "runners": [
                *self.initial_frame["params"]["snapshot"]["runners"],
                {"id": "alternate", "display_name": "第二执行器", "available": True,
                 "detected_models": ["fast-model", "deep-model"], "default_model": "fast-model",
                 "model_thinking_levels": {"fast-model": ["low"], "deep-model": ["xhigh"]},
                 "model_service_tiers": {"fast-model": [], "deep-model": SPEED_TIERS}},
                {"id": "unavailable", "display_name": "不可用执行器", "available": False},
            ],
        }})
        roots = self.render()
        empty = find_ui(roots["main_view"], key="chat-empty")
        find_ui(empty, kind="avatar", size=64, shape="squircle", variant="bauhaus")
        self.assertEqual([node["value"] for node in empty["children"] if node["kind"] == "text"],
                         ["还没有消息", "在「全部成员」添加成员后，即可发起协作。"])
        self.assertFalse(any(node.get("action_id") == "add_member" for node in walk_ui(roots["main_view"])))
        members = roots["command_tab"]
        tab = find_ui(members, key="workspace-tabs")
        self.assertEqual(tab["selected"], "members")
        self.assertEqual([option["value"] for option in tab["options"]], ["members", "settings", "history", "canvas"])
        self.click(members, "add_member", slot="command_tab")
        self.assertFalse(any(frame.get("method") == "ui.show_dialog" for frame in self.frames()))
        panel = self.render()["command_tab"]
        form = find_ui(panel, key="panel-member-form")
        self.assertEqual(find_ui(form, action_id="open_member_templates")["label"], "管理模版")
        picker = find_ui(form, key="mf_model_picker")
        self.assertEqual(picker, {
            "kind": "model_picker", "key": "mf_model_picker", "action_id": "mf_model_picker",
            "runner_id": "runner", "model": "model", "thinking_level": "high", "service_tier": None,
            "allow_runner_switch": True, "allow_default": False, "full_width": True,
            "placeholder": "选择执行器与模型", "payload": {"group_id": group_id},
        })
        self.assertFalse({"mf_alias", "mf_runner", "mf_model", "mf_thinking_level"} &
                         {node.get("key") for node in walk_ui(form)})
        inputs = {"mf_display_name": "开发", "mf_role_prompt": "实现功能"}
        text_fields = {key: find_ui(form, key=key) for key in inputs}
        selection = {"runner_id": "alternate", "model": "deep-model", "thinking_level": "xhigh", "service_tier": "priority"}
        self.pick_model(form, **selection)
        form = find_ui(self.render()["command_tab"], key="panel-member-form")
        self.assertEqual({key: find_ui(form, key="mf_model_picker")[key] for key in selection}, selection)
        self.assertEqual({key: find_ui(form, key=key) for key in inputs}, text_fields)
        for runner_id in ("missing", "unavailable"):
            self.pick_model(form, runner_id)
            self.assertEqual(self.frames()[0]["params"]["message"], "请选择可用的执行器")
            self.assertEqual({key: self.plugin.panel_member_form[key] for key in selection}, selection)
        self.click(form, "mf_is_lead", slot="command_tab", checked=True)
        self.click(form, "mf_permission_mode", slot="command_tab", value="auto_execute")
        self.assertEqual(find_ui(form, action_id="save_member")["include_input_keys"], list(inputs))
        self.click(form, "save_member", slot="command_tab", inputs=inputs)
        member = self.plugin.store.list_members(group_id)[0]
        self.assertEqual({key: member[key] for key in selection}, selection)
        self.assertEqual((member["display_name"], member["role_prompt"]), ("开发", "实现功能"))
        self.assertEqual((member["permission_mode"], member["can_edit_files"]), ("auto_execute", 1))
        self.assertIsNone(member["session_id"])
        self.assertEqual(self.plugin.store.get_group(group_id)["lead_member_id"], member["id"])

        panel = self.render()["command_tab"]
        self.assertEqual(find_ui(panel, value="第二执行器 · deep-model · 最大 xhigh")["tone"], "muted")
        self.assertEqual({node["label"] for node in walk_ui(panel) if node["kind"] == "badge"},
                         {"Lead", "Fast", "1"})
        self.click(panel, "edit_member", slot="command_tab")
        self.assertFalse(any(frame.get("method") == "ui.show_dialog" for frame in self.frames()))
        form = find_ui(self.render()["command_tab"], key="panel-member-form")
        self.assertEqual(find_ui(form, key="mf_display_name")["value"], "开发")
        self.assertEqual(find_ui(form, key="mf_model_picker")["runner_id"], "alternate")
        self.click(form, "save_member", slot="command_tab", inputs={**inputs, "mf_display_name": "资深开发"})
        updated, = self.plugin.store.list_members(group_id)
        self.assertEqual((updated["id"], updated["display_name"]), (member["id"], "资深开发"))

    def test_manage_member_templates_without_a_group(self):
        roots = self.render()
        self.assertIsNone(self.plugin.group_id)
        self.click(roots["main_view"], "open_member_templates")
        self.assertFalse(find_ui(roots["main_view"], action_id="open_member_templates").get("right_panel_trigger"))
        opened, = self.frames()
        self.assertEqual((opened["method"], opened["params"]),
                         ("ui.set_surface", {"entry_id": "view_options", "open": True, "mode": "tab"}))
        self.reply(opened, {})
        self.slot_visible("command_tab", True)
        panel = self.render()["command_tab"]
        self.assertEqual(find_ui(panel, value="还没有成员模版")["tone"], "muted")
        self.click(panel, "add_member_template", slot="command_tab")
        form = find_ui(self.render()["command_tab"], key="panel-template-form")
        picker = find_ui(form, kind="model_picker", key="mf_model_picker")
        self.assertIsNone(picker["service_tier"])
        self.pick_model(form, "runner", model="model", thinking_level="high", service_tier="priority", slot="command_tab")
        self.click(form, "mf_is_lead", slot="command_tab", checked=True)
        self.click(form, "mf_permission_mode", slot="command_tab", value="full_access")
        self.click(form, "mf_allow_multi", slot="command_tab", checked=True)
        form = find_ui(self.render()["command_tab"], key="panel-template-form")
        self.assertEqual(find_ui(form, value="在支持的执行器中可免审批读写工作区外目录，例如 /Applications/。")["tone"],
                         "warning")
        self.click(form, "mf_max_concurrency", slot="command_tab", value="5")
        inputs = {"mf_display_name": "审核", "mf_role_prompt": "复核结果"}
        self.click(form, "save_member_template", slot="command_tab", inputs=inputs)

        panel = self.render()["command_tab"]
        card = find_ui(panel, action_id="edit_member_template", label="编辑模版")
        template = self.plugin.store.get_member_template(card["payload"]["template_id"])
        self.assertEqual((template["permission_mode"], template["can_edit_files"]), ("full_access", 1))
        for value in ("审核", "执行器 · model · 最大 high · Fast", "复核结果"):
            find_ui(panel, value=value)
        self.assertEqual({node["label"] for node in walk_ui(panel) if node["kind"] == "badge"},
                         {"Lead", "完全访问", "×5"})
        self.assertFalse(any(node.get("action_id") == "apply_member_template" for node in walk_ui(panel)))
        self.click(panel, "edit_member_template", slot="command_tab")
        form = find_ui(self.render()["command_tab"], key="panel-template-form")
        self.assertEqual(find_ui(form, key="mf_display_name")["value"], "审核")
        self.assertEqual(find_ui(form, key="mf_model_picker")["service_tier"], "priority")
        other = self.plugin.store.create_member_template("Équipe", "runner")
        self.click(form, "save_member_template", slot="command_tab", inputs={**inputs, "mf_display_name": "équipe"})
        toast, = self.frames()
        self.assertEqual((toast["event"], toast["params"]["message"]), ("app.toast", "模版 équipe 已存在"))
        self.assertEqual(self.plugin.template_form["id"], template["id"])
        self.assertEqual(self.plugin.store.get_member_template(template["id"])["name"], "审核")
        self.plugin.store.delete_member_template(other["id"])
        self.pick_model(form, "runner", model="model", thinking_level="high", service_tier="default", slot="command_tab")
        self.click(form, "save_member_template", slot="command_tab", inputs={**inputs, "mf_display_name": "验收"})
        updated = self.plugin.store.get_member_template(template["id"])
        self.assertEqual((updated["name"], updated["service_tier"]), ("验收", "default"))

        panel = self.render()["command_tab"]
        find_ui(panel, value="执行器 · model · 最大 high")
        for submitted in (False, True):
            self.click(panel, "delete_member_template", slot="command_tab")
            dialog, = self.frames()
            self.assertEqual(dialog["method"], "ui.show_dialog")
            self.assertEqual(dialog["params"]["title"], "删除模版 验收？")
            self.assertIsNotNone(self.plugin.store.get_member_template(template["id"]))
            self.reply(dialog, {"submitted": submitted, "values": {}})
        self.assertEqual(self.plugin.store.list_member_templates(), [])
        self.assertEqual(find_ui(self.render()["command_tab"], value="还没有成员模版")["tone"], "muted")

    def test_copy_member_to_template_and_keep_member_and_command_tab_drafts_isolated(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        member = store.add_member(group_id, "开发", "runner", model="model", thinking_level="high", service_tier="priority",
                                  role_prompt="实现功能", is_lead=True, permission_mode="auto_execute", max_concurrency=4)
        store.create_member_template("开发", "runner")
        self.plugin.select_group(group_id)
        self.switch_tab("members")
        panel = self.render()["command_tab"]
        self.assertEqual(find_ui(panel, action_id="save_member_as_template")["icon"], "copy")
        self.click(panel, "save_member_as_template", slot="command_tab")
        self.assertEqual(self.frames(), [])
        form = find_ui(self.render()["command_tab"], key="panel-template-form")
        inputs = {"mf_display_name": "开发", "mf_role_prompt": "实现功能"}
        self.assertEqual({key: find_ui(form, key=key)["value"] for key in inputs}, inputs)
        self.click(form, "save_member_template", slot="command_tab", inputs=inputs)
        self.assertEqual(self.frames()[0]["params"]["message"], "模版 开发 已存在")
        self.click(form, "save_member_template", slot="command_tab", inputs={**inputs, "mf_display_name": "开发通用"})
        copied = store.list_member_templates()[1]
        self.assertEqual(copied["avatar"], {"variant": "face", "seed": "member:开发通用"})
        for key in ("runner_id", "model", "thinking_level", "service_tier", "role_prompt",
                    "is_lead", "permission_mode", "can_edit_files", "max_concurrency"):
            self.assertEqual(copied[key], member[key], key)

        roots = self.render()
        sidebar = roots["left_sidebar"]
        header = find_ui(sidebar, key="sidebar-header")
        templates = find_ui(header, action_id="open_member_templates")
        self.assertTrue(templates["icon_only"])
        self.assertEqual(templates["tooltip"], "成员模版 (2)")
        self.assertTrue(find_ui(header, action_id="new_group"))
        self.assertEqual([n for n in walk_ui(sidebar) if n.get("action_id") == "open_member_templates"], [templates])
        self.switch_tab("members")
        self.click(self.render()["command_tab"], "add_member", slot="command_tab")
        self.action("mf_permission_mode", slot="command_tab", value="read_only")
        self.click(self.render()["command_tab"], "open_member_templates", slot="command_tab")
        self.click(self.render()["command_tab"], "add_member_template", slot="command_tab")
        self.action("mf_permission_mode", slot="command_tab", value="full_access")
        self.action("mf_permission_mode", slot="main_view", value="auto_execute")
        form = self.render()["command_tab"]
        self.assertEqual(find_ui(form, key="mf_permission_mode")["selected"], "full_access")
        self.click(form, "cancel_template_form", slot="command_tab")
        self.switch_tab("members")
        self.assertEqual(find_ui(self.render()["command_tab"], key="mf_permission_mode")["selected"], "read_only")

    def test_apply_template_refreshes_both_text_fields_and_preserves_unavailable_options(self):
        store = self.plugin.store
        group_id = store.create_group("新群聊", "ws")["id"]
        unavailable = store.create_member_template(
            "旧模版", "missing-runner", model="missing-model", thinking_level="ultra", role_prompt="旧角色",
            is_lead=True, can_edit_files=True, max_concurrency=5,
        )
        missing_model = store.create_member_template("旧模型", "runner", model="missing-model")
        usable = store.create_member_template("开发", "runner", model="model", thinking_level="high", service_tier="priority",
                                              role_prompt="新角色", is_lead=True, can_edit_files=True, max_concurrency=4)
        self.plugin.select_group(group_id)
        self.switch_tab("members")
        self.click(self.render()["command_tab"], "add_member", slot="command_tab")
        form = find_ui(self.render()["command_tab"], key="panel-member-form")
        before = self.plugin.panel_revision
        for offset, template in enumerate((unavailable, missing_model, usable), start=1):
            picker = find_ui(form, key="member-template-picker")
            choice = find_ui(picker, key=f"apply-template-{template['id']}")
            self.click(choice, "apply_member_template", slot="command_tab")
            form = find_ui(self.render()["command_tab"], key="panel-member-form")
            self.assertEqual(self.plugin.panel_revision, before + offset)
            self.assertEqual(find_ui(form, kind="avatar", size=64)["seed"], template["avatar"]["seed"])
            name = find_ui(form, key="mf_display_name")
            role = find_ui(form, key="mf_role_prompt")
            self.assertEqual((name["value"], name["action_id"]), (template["name"], f"mf_text_{before + offset}"))
            self.assertEqual((role["value"], role["revision"]), (template["role_prompt"], before + offset))
            model_picker = find_ui(form, key="mf_model_picker")
            for key in ("runner_id", "model", "thinking_level", "service_tier"):
                self.assertEqual(model_picker[key], template[key])
            if template is unavailable:
                self.assertEqual(find_ui(form, value="当前执行器不可用")["tone"], "warning")
                self.assertTrue(find_ui(form, action_id="save_member")["disabled"])
            elif template is missing_model:
                self.assertEqual(find_ui(form, value=ui.UNAVAILABLE_MODEL_MESSAGE)["tone"], "warning")
                self.assertTrue(find_ui(form, action_id="save_member")["disabled"])
            else:
                self.assertTrue(find_ui(form, key="mf_is_lead")["checked"])
                self.assertEqual(find_ui(form, key="mf_permission_mode")["selected"], "global")
                self.assertEqual(find_ui(form, key="mf_max_concurrency")["selected"], "4")
        self.click(form, "save_member", slot="command_tab",
                   inputs={"mf_display_name": usable["name"], "mf_role_prompt": usable["role_prompt"]})
        member, = store.list_members(group_id)
        self.assertEqual((member["display_name"], member["role_prompt"], member["max_concurrency"]), ("开发", "新角色", 4))
        self.assertEqual(member["service_tier"], "priority")
        self.assertEqual(member["avatar"], usable["avatar"])
        self.click(self.render()["command_tab"], "edit_member", slot="command_tab")
        form = find_ui(self.render()["command_tab"], key="panel-member-form")
        self.assertFalse(any(node.get("key") == "member-template-picker" for node in walk_ui(form)))

    def test_applied_retired_model_must_be_replaced_before_member_is_saved(self):
        store = self.plugin.store
        template = store.create_member_template("旧模版", "runner", model="retired")
        for selection in ("model", None):
            with self.subTest(selection=selection):
                group_id = store.create_group("研发", "ws")["id"]
                self.plugin.select_group(group_id)
                self.switch_tab("members")
                self.click(self.render()["command_tab"], "add_member", slot="command_tab")
                self.action("apply_member_template", slot="command_tab", group_id=group_id, template_id=template["id"])
                form = find_ui(self.render()["command_tab"], key="panel-member-form")
                self.assertTrue(find_ui(form, action_id="save_member")["disabled"])
                inputs = {"mf_display_name": "开发", "mf_role_prompt": ""}
                self.action("save_member", slot="command_tab", group_id=group_id, inputs=inputs)
                toast, = self.frames()
                self.assertEqual((toast["event"], toast["params"]["message"]),
                                 ("app.toast", ui.UNAVAILABLE_MODEL_MESSAGE))
                self.assertEqual(store.list_members(group_id), [])
                self.pick_model(form, "runner", model=selection, thinking_level="high")
                form = find_ui(self.render()["command_tab"], key="panel-member-form")
                self.click(form, "save_member", slot="command_tab", inputs=inputs)
                member, = store.list_members(group_id)
                self.assertEqual(member["model"], selection)

    def test_only_template_shows_explicit_standard_for_model_with_default_fast(self):
        store = self.plugin.store
        self.plugin.runners["runner"].update(
            default_model="model", model_default_service_tiers={"model": "priority"},
        )
        group_id = store.create_group("研发", "ws")["id"]
        standard = store.add_member(group_id, "开发", "runner", service_tier="default")
        implicit = store.add_member(group_id, "审核", "runner")
        standard_template = store.create_member_template("开发模版", "runner", service_tier="default")
        implicit_template = store.create_member_template("审核模版", "runner")
        self.plugin.select_group(group_id)

        self.switch_tab("members")
        panel = self.render()["command_tab"]
        card = find_ui(panel, key=f"panel-member-{standard['id']}")
        self.assertTrue(find_ui(card, value="执行器 · model · 最大 high", style="mono")["truncate"])
        self.assertEqual([node["label"] for node in walk_ui(card) if node["kind"] == "badge"], ["执行"])
        implicit_card = find_ui(panel, key=f"panel-member-{implicit['id']}")
        find_ui(implicit_card, value="执行器 · model · 最大 high")
        self.assertEqual([node["label"] for node in walk_ui(implicit_card) if node["kind"] == "badge"], ["审核"])
        find_ui(implicit_card, value="待命")
        self.action("open_member_templates", slot="left_sidebar")
        panel = self.render()["command_tab"]
        self.assertEqual(len(find_ui(panel, kind="grid", columns=3)["children"]), 2)
        find_ui(find_ui(panel, key=f"panel-template-{standard_template['id']}"), value="执行器 · model · 最大 high · 标准")
        find_ui(find_ui(panel, key=f"panel-template-{implicit_template['id']}"), value="执行器 · model · 最大 high")

    def test_saved_missing_service_tier_allows_metadata_edits_only(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        member = store.add_member(group_id, "开发", "runner", model="model", thinking_level="high", service_tier="priority")
        member = store.update_member(member["id"], session_id="existing", last_seen_msg_id=42)
        self.plugin.sessions["existing"] = {"id": "existing", "status": "idle", "service_tier": "priority"}
        template = store.create_member_template("审核", "runner", model="model", thinking_level="high", service_tier="priority")
        self.plugin.select_group(group_id)
        self.switch_tab("members")
        self.plugin.runners["runner"].update(model_service_tiers={"model": SPEED_TIERS[:1]}, thinking_levels=["medium", "high"])
        for slot, form_key, edit, save, record, get_record, name_field in (
            ("command_tab", "panel-member-form", "edit_member", "save_member", member, store.get_member, "display_name"),
            ("command_tab", "panel-template-form", "edit_member_template", "save_member_template", template,
             store.get_member_template, "name"),
        ):
            with self.subTest(slot=slot):
                if form_key == "panel-template-form":
                    self.action("open_member_templates", slot="left_sidebar")
                self.click(self.render()[slot], edit, slot=slot)
                form = find_ui(self.render()[slot], key=form_key)
                self.assertEqual(find_ui(form, value=ui.UNAVAILABLE_SERVICE_TIER_MESSAGE)["tone"], "warning")
                self.assertFalse(find_ui(form, action_id=save)["disabled"])
                inputs = {"mf_display_name": "新名称", "mf_role_prompt": "新角色说明"}
                self.click(form, save, slot=slot, inputs=inputs)
                messages = self.frames()
                self.assertFalse(any(frame.get("method") == "core.update_session" for frame in messages))
                updated = get_record(record["id"])
                self.assertEqual((updated[name_field], updated["role_prompt"], updated["service_tier"]),
                                 ("新名称", "新角色说明", "priority"))

                self.click(self.render()[slot], edit, slot=slot)
                form = find_ui(self.render()[slot], key=form_key)
                self.pick_model(form, "runner", model="model", thinking_level="medium", service_tier="priority", slot=slot)
                form = find_ui(self.render()[slot], key=form_key)
                self.assertTrue(find_ui(form, action_id=save)["disabled"])
                self.action(save, slot=slot, group_id=group_id, inputs=inputs)
                self.assertEqual(self.frames()[0]["params"]["message"], ui.UNAVAILABLE_SERVICE_TIER_MESSAGE)
                self.assertEqual(get_record(record["id"]), updated)
        updated_member = store.get_member(member["id"])
        self.assertEqual((updated_member["session_id"], updated_member["last_seen_msg_id"]), ("existing", 42))

    def test_incompatible_service_tier_is_rejected_in_member_and_template_forms(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        self.plugin.select_group(group_id)
        self.switch_tab("members")
        self.plugin.runners["runner"].update(default_model="model", model_service_tiers={"model": []})
        inputs = {"mf_display_name": "开发", "mf_role_prompt": ""}
        for slot, form_key, add, save in (
            ("command_tab", "panel-member-form", "add_member", "save_member"),
            ("command_tab", "panel-template-form", "add_member_template", "save_member_template"),
        ):
            with self.subTest(slot=slot):
                if form_key == "panel-template-form":
                    self.action("open_member_templates", slot="left_sidebar")
                self.click(self.render()[slot], add, slot=slot)
                form = find_ui(self.render()[slot], key=form_key)
                self.pick_model(form, "runner", model="model", thinking_level="high", service_tier="priority", slot=slot)
                form = find_ui(self.render()[slot], key=form_key)
                self.assertEqual(find_ui(form, value=ui.UNAVAILABLE_SERVICE_TIER_MESSAGE)["tone"], "warning")
                self.assertTrue(find_ui(form, action_id=save)["disabled"])
                self.action(save, slot=slot, group_id=group_id, inputs=inputs)
                self.assertEqual(self.frames()[0]["params"]["message"], ui.UNAVAILABLE_SERVICE_TIER_MESSAGE)
                self.assertEqual(store.list_members(group_id), [])
                self.assertEqual(store.list_member_templates(), [])

    def test_both_forms_require_maximum_on_supported_models_including_legacy_records(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        self.plugin.select_group(group_id)
        self.switch_tab("members")
        runner = self.plugin.runners["runner"]
        runner.update(detected_models=["plain", "model"], default_model="model",
                      model_thinking_levels={"model": ["xhigh", "high"], "plain": []},
                      default_thinking_level="high")
        member = store.add_member(group_id, "开发", "runner", model="model")
        template = store.create_member_template("开发", "runner", model="model")
        inputs = {"mf_display_name": "开发", "mf_role_prompt": ""}
        for slot, key, add, edit, save, record, load in (
            ("command_tab", "panel-member-form", "add_member", "edit_member", "save_member", member, store.get_member),
            ("command_tab", "panel-template-form", "add_member_template", "edit_member_template",
             "save_member_template", template, store.get_member_template),
        ):
            with self.subTest(slot=slot):
                if key == "panel-template-form":
                    self.action("open_member_templates", slot="left_sidebar")
                self.click(self.render()[slot], add, slot=slot)
                form = find_ui(self.render()[slot], key=key)
                picker = find_ui(form, key="mf_model_picker")
                self.assertEqual((picker["allow_default"], picker["model"], picker["thinking_level"]),
                                 (False, "model", "high"))
                self.pick_model(form, "runner", model="model", slot=slot)
                form = find_ui(self.render()[slot], key=key)
                self.assertTrue(find_ui(form, action_id=save)["disabled"])
                self.action(save, slot=slot, group_id=group_id,
                            inputs={**inputs, "mf_display_name": "不能保存"})
                self.assertEqual(self.frames()[0]["params"]["message"], ui.MISSING_MAX_THINKING_MESSAGE)

                self.click(form, "cancel_template_form" if key == "panel-template-form" else "cancel_member_form", slot=slot)
                self.click(self.render()[slot], edit, slot=slot)
                form = find_ui(self.render()[slot], key=key)
                self.assertEqual(find_ui(form, value=ui.MISSING_MAX_THINKING_MESSAGE)["tone"], "warning")
                self.assertTrue(find_ui(form, action_id=save)["disabled"])
                self.action(save, slot=slot, group_id=group_id, inputs=inputs)
                self.assertEqual(self.frames()[0]["params"]["message"], ui.MISSING_MAX_THINKING_MESSAGE)
                self.assertEqual(load(record["id"]), record)
                self.pick_model(form, "runner", model="plain", slot=slot)
                self.click(find_ui(self.render()[slot], key=key), save, slot=slot, inputs=inputs)
                saved = load(record["id"])
                self.assertEqual((saved["model"], saved["thinking_level"]), ("plain", None))

        runner["detected_models"] = []
        self.plugin.open_member_form()
        self.plugin.group_changed()
        picker = find_ui(self.render()["command_tab"], key="mf_model_picker")
        self.assertTrue(picker["allow_default"])

    def test_editing_options_updates_existing_session_and_keeps_context(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        member = store.add_member(group_id, "开发", "runner", model="model")
        store.update_member(member["id"], session_id="existing", last_seen_msg_id=42)
        store.update_member(member["id"], prompt_seeded=True)
        self.plugin.runners["runner"].update(thinking_levels=["medium", "high"], default_thinking_level="medium")
        self.plugin.sessions["existing"] = {"id": "existing", "status": "idle", "model": "model"}
        self.plugin.select_group(group_id)
        self.switch_tab("members")
        panel = self.render()["command_tab"]
        self.assertEqual(find_ui(panel, value="执行器 · model · 最大 medium")["tone"], "muted")
        inputs = {"mf_display_name": "开发", "mf_role_prompt": ""}

        def change(panel, thinking_level, service_tier, permission):
            self.click(panel, "edit_member", slot="command_tab")
            form = find_ui(self.render()["command_tab"], key="panel-member-form")
            self.pick_model(form, "runner", model="model", thinking_level=thinking_level, service_tier=service_tier)
            self.click(form, "mf_permission_mode", slot="command_tab", value=permission)
            form = find_ui(self.render()["command_tab"], key="panel-member-form")
            self.click(form, "save_member", slot="command_tab", inputs=inputs)
            return next(frame for frame in self.frames() if frame.get("method") == "core.update_session")

        update = change(panel, "medium", "priority", "auto_execute")
        self.assertEqual(update["params"], {"session_id": "existing", "thinking_level": "medium", "service_tier": "priority", "permission_mode": "auto_execute"})
        self.assertEqual(store.get_member(member["id"])["service_tier"], "priority")
        self.plugin.handle_frame({"id": update["id"], "ok": False,
                                  "error": {"code": "busy", "message": "会话正在运行"}})
        self.assertEqual(store.get_member(member["id"])["service_tier"], "priority")
        self.assertIsNone(self.plugin.sessions["existing"].get("service_tier"))
        self.assertTrue(any(frame.get("event") == "app.toast" for frame in self.frames()))
        self.plugin.handle_frame({"event": "core.session_updated", "params": {
            "session": {**self.plugin.sessions["existing"], "status": "idle"},
        }})
        retried = next(frame for frame in self.frames() if frame.get("method") == "core.update_session")
        self.assertEqual(retried["params"], update["params"])
        self.reply(retried, {"id": "existing", "thinking_level": "medium", "service_tier": "priority", "permission_mode": "auto_execute"})
        self.assertEqual(store.get_member(member["id"])["service_tier"], "priority")
        self.assertEqual(self.plugin.sessions["existing"]["service_tier"], "priority")

        panel = self.render()["command_tab"]
        find_ui(panel, value="执行器 · model · 最大 medium")
        find_ui(panel, kind="badge", label="Fast")
        self.assertEqual(store.get_member(member["id"])["permission_mode"], "auto_execute")
        cleared = change(panel, "high", None, "global")
        self.assertEqual(cleared["params"], {"session_id": "existing", "thinking_level": "high", "service_tier": None, "permission_mode": None})
        self.reply(cleared, {"id": "existing", "thinking_level": "high", "service_tier": None})
        updated = store.get_member(member["id"])
        self.assertEqual((updated["session_id"], updated["last_seen_msg_id"], updated["prompt_seeded"],
                          updated["thinking_level"], updated["service_tier"]), ("existing", 42, 0, "high", None))

        store.update_member(member["id"], delegated_thinking_level="medium")
        self.plugin.runners["runner"]["thinking_levels"] = ["high", "low", "medium"]
        lowered = change(self.render()["command_tab"], "low", None, "global")
        self.assertEqual(lowered["params"]["thinking_level"], "low")
        self.reply(lowered, {"id": "existing", "thinking_level": "low"})
        updated = store.get_member(member["id"])
        self.assertEqual((updated["thinking_level"], updated["delegated_thinking_level"], updated["session_id"]),
                         ("low", None, "existing"))

    def test_empty_topic_shortcuts_append_mentions_without_sending_or_resetting_attachments(self):
        store = self.plugin.store
        group = store.create_group("研发", "ws", "一起完成迭代")
        lead = store.add_member(group["id"], "规划者", "runner", is_lead=True)
        worker = store.add_member(group["id"], "开发", "runner", max_concurrency=3)
        self.plugin.select_group(group["id"])
        main = self.render()["main_view"]
        composer = find_ui(main, kind="chat_composer")
        empty = find_ui(main, key="chat-empty")
        find_ui(empty, value="研发")
        find_ui(empty, value="一起完成迭代")
        chips = find_ui(empty, key="mention-members", wrap=True)
        first = find_ui(chips, key=f"mention-{lead['id']}")
        second = find_ui(chips, key=f"mention-{worker['id']}")
        find_ui(first, value="· Lead")
        find_ui(second, value="· 最多 3 任务")
        self.click(first, "mention_member")
        updated = find_ui(self.render()["main_view"], kind="chat_composer")
        self.assertEqual((updated["value"], updated["revision"]), ("@规划者 ", composer["revision"]))
        self.action(composer["action_id"], value="")
        self.assertEqual(find_ui(self.render()["main_view"], kind="chat_composer")["value"], "")
        self.click(first, "mention_member")
        self.assertEqual(find_ui(self.render()["main_view"], kind="chat_composer")["value"], "@规划者 ")
        self.action(composer["action_id"], value="@规划者 看看")
        self.click(second, "mention_member")
        self.assertEqual(find_ui(self.render()["main_view"], kind="chat_composer")["value"], "@规划者 看看 @开发 ")
        self.assertEqual(store.list_messages(group["id"]), [])
        another = store.create_topic(group["id"])
        self.plugin.select_group(group["id"], another["id"])
        self.click(first, "mention_member")
        self.assertEqual(self.plugin.composer_draft, "")

    def test_member_cards_show_compact_metadata_and_active_slots(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        lead = store.add_member(group_id, "规划者", "runner", is_lead=True)
        store.update_member(lead["id"], session_id="lead")
        self.plugin.sessions["lead"] = {"status": "idle", "usage": {
            "session_total": {"total_tokens": 123}, "context": {"used_tokens": 75, "window_tokens": 100},
        }}
        worker = store.add_member(group_id, "开发", "runner", model="model", max_concurrency=5,
                                  permission_mode="read_only")
        for slot, status in [(1, "running"), (2, "idle")]:
            instance = store.get_or_create_instance(worker["id"], slot)
            store.update_instance(instance["id"], session_id=f"slot{slot}")
            self.plugin.sessions[f"slot{slot}"] = {"status": status, "usage": {
                "context": {"used_tokens": 72 if slot == 1 else 41, "window_tokens": 100},
            }}
        self.plugin.select_group(group_id)
        self.switch_tab("members")
        panel = self.render()["command_tab"]
        self.assertNotIn("本群累计 Token", json.dumps(panel, ensure_ascii=False))
        self.assertEqual(sum(node["kind"] == "divider" for node in walk_ui(panel)), 0)
        card = find_ui(panel, key=f"panel-member-{lead['id']}")
        self.assertEqual([card[prop] for prop in ("kind", "surface", "border", "radius", "padding", "gap")],
                         ["box", "surface", True, "md", "sm", "sm"])
        self.assertNotIn("跟随全局", json.dumps(card, ensure_ascii=False))
        heading = card["children"][0]
        find_ui(heading, kind="badge", label="Lead")
        edit, menu = [node for node in walk_ui(heading) if node["kind"] == "button"]
        self.assertEqual((edit["action_id"], edit["icon"]), ("edit_member", "pencil"))
        self.assertEqual(menu["icon"], "ellipsis")
        self.assertEqual([item["action_id"] for item in menu["menu_items"]],
                         ["save_member_as_template", "remove_member"])
        self.assertFalse(menu["menu_items"][-1]["disabled"])
        for item in menu["menu_items"]:
            self.assertEqual(item["payload"], {"group_id": group_id, "topic_id": self.plugin.topic_id,
                                               "member_id": lead["id"]})
        self.assertNotIn("hover", card["node_style"])
        self.assertNotIn("暂无用量", json.dumps(panel, ensure_ascii=False))
        meter = find_ui(card, kind="chart", variant="meter")["items"][0]
        self.assertEqual((meter["value"], meter["color"]), (0.75, "$status.warning"))
        card = find_ui(panel, key=f"panel-member-{worker['id']}")
        find_ui(card, value="执行器 · model · 最大 high · ×5")
        find_ui(card, kind="badge", label="只读")
        find_ui(card, kind="badge", label="执行")
        self.assertNotIn("已创建", json.dumps(card, ensure_ascii=False))
        find_ui(card, action_id="select_member", label="在画布查看")
        find_ui(card, kind="dot", pulse=True)
        self.assertTrue(find_ui(card, action_id="remove_member")["disabled"])
        for slot, action in [(1, "stop_member"), (2, "reset_member")]:
            row = find_ui(card, key=f"panel-instance-{worker['id']}#{slot}")
            find_ui(row, value=f"槽位 {slot}")
            self.assertEqual(find_ui(row, action_id="open_session")["payload"]["session_id"], f"slot{slot}")
            meter = find_ui(row, kind="chart", variant="meter")["items"][0]
            self.assertEqual(meter["value"], 0.72 if slot == 1 else 0.41)
            self.assertEqual(meter["color"], "$status.warning" if slot == 1 else "$accent")
            self.assertEqual(find_ui(row, action_id=action)["payload"]["instance_slot"], slot)

    def test_workspace_group_settings(self):
        self.plugin.workspaces["second"] = {"id": "second", "name": "另一工作区"}
        store = self.plugin.store
        group_id = store.create_group("研发", "ws", "旧群简介")["id"]
        member = store.add_member(group_id, "开发", "runner")
        message = store.append_message(group_id, "user", "你", "讨论进展")
        store.reset_member_session(member["id"], "已同步进展", message["id"])
        self.plugin.select_group(group_id)
        self.plugin.handle_frame({"event": "ui.slot_state", "params": {"slot": "right_panel", "visible": True}})
        roots = self.render()
        header = roots["header_tools"]
        triggers = [node for node in walk_ui(header) if node.get("right_panel_trigger")]
        self.assertEqual([node["action_id"] for node in triggers], ["view_options"])
        self.switch_tab("settings")
        panel = self.render()["command_tab"]
        self.assertEqual(find_ui(panel, key="workspace-tabs")["selected"], "settings")
        settings = find_ui(panel, key="panel-group-settings")
        self.assertIn("已同步进展", json.dumps(settings, ensure_ascii=False))
        self.assertEqual(find_ui(settings, key="gs_name")["value"], "研发")
        self.click(settings, "gs_workspace", slot="command_tab", value="second")
        self.assertNotIn("群简介", json.dumps(settings, ensure_ascii=False))
        self.assertEqual(len(find_ui(settings, kind="grid", columns=2)["children"]), 4)
        save = find_ui(settings, action_id="save_group_settings")
        archive = find_ui(settings, action_id="archive_group")
        for node, label, icon, tone in [(save, "保存群聊设置", "check", "primary"), (archive, "归档此群聊", "archive", "ghost")]:
            self.assertEqual((node["label"], node["icon"], node["tone"], node["icon_only"]), (label, icon, tone, False))
            self.assertTrue(node["full_width"])
        self.click(settings, "gs_follow_up_mode", slot="command_tab", value="queue")
        inputs = {"gs_name": "发布", "gs_context_warn_percent": "80", "gs_watchdog_idle_seconds": "90", "gs_watchdog_tool_seconds": "300"}
        self.assertEqual(find_ui(settings, key="gs_watchdog_tool_seconds")["value"], "1800")
        for invalid in ("29", "1.5", ""):
            self.click(settings, "save_group_settings", slot="command_tab",
                       inputs={**inputs, "gs_watchdog_tool_seconds": invalid})
            self.assertEqual(self.frames()[0]["params"]["tone"], "warning")
            self.assertNotIn("watchdog_tool_seconds", store.get_group(group_id)["rules"])
        self.click(settings, "save_group_settings", slot="command_tab", inputs={**inputs, "gs_context_warn_percent": "99"})
        self.assertEqual(self.frames()[0]["params"]["tone"], "warning")
        self.assertEqual(store.get_group(group_id)["name"], "研发")
        self.assertEqual(find_ui(settings, action_id="save_group_settings")["include_input_keys"], list(inputs))
        self.click(settings, "save_group_settings", slot="command_tab", inputs=inputs)
        saved = self.frames()
        self.assertFalse(any(frame.get("method") == "ui.show_dialog" for frame in saved))
        group = store.get_group(group_id)
        self.assertEqual((group["name"], group["description"], group["workspace_id"]),
                         ("发布", "旧群简介", "second"))
        reloaded = Store(self.directory.name)
        self.addCleanup(reloaded.close)
        self.assertEqual(reloaded.get_group(group_id)["rules"],
                         {"context_warn_percent": 80, "watchdog_idle_seconds": 90, "watchdog_tool_seconds": 300, "follow_up_mode": "queue"})
        self.assertEqual(self.plugin.settings["follow_up_mode"], "steer")
        settings = self.render()["command_tab"]
        self.assertEqual(find_ui(settings, key="gs_follow_up_mode")["selected"], "queue")
        self.click(settings, "clear_summary", slot="command_tab")
        dialog, = self.frames()
        self.assertEqual(dialog["method"], "ui.show_dialog")
        self.reply(dialog, {"submitted": True, "values": {}})
        group = store.get_group(group_id)
        self.assertEqual((group["summary"], group["summary_until_msg_id"]), ("", 0))

        settings = self.render()["command_tab"]
        self.assertTrue(find_ui(settings, action_id="clear_summary")["disabled"])
        self.click(settings, "archive_group", slot="command_tab")
        dialog, = self.frames()
        self.assertEqual(dialog["method"], "ui.show_dialog")
        self.reply(dialog, {"submitted": True, "values": {}})
        self.assertTrue(store.get_group(group_id)["archived"])
        self.assertEqual(store.list_groups(), [])
        roots = self.render()
        self.assertIn("先在左侧选择一个群聊", json.dumps(roots["right_panel"], ensure_ascii=False))
        self.assertFalse(any(node.get("action_id") == "select_group" for node in walk_ui(roots["left_sidebar"])))

    def test_sidebar_groups_workspaces_and_shows_latest_messages(self):
        self.plugin.workspaces["second"] = {"id": "second", "name": "工具库"}
        store = self.plugin.store
        empty = store.create_group("待办", "ws")["id"]
        busy = store.create_group("工具维护", "second")["id"]
        chosen = store.create_group("研发", "ws")["id"]
        store.add_member(chosen, "架构师", "runner")
        store.add_member(chosen, "开发", "runner")
        earlier = store.append_message(chosen, "user", "你", "原先的消息")
        latest = store.append_message(chosen, "member", "架构师", "先补固定底栏\n再核对间距")
        busy_message = store.append_message(busy, "bot", "Bot", "继续工具维护")
        store.add_unread(empty)
        store.add_unread(busy)
        store.create_run(busy, busy_message["id"], "targeted")
        store.update_message(earlier["id"], content="改过的旧消息")
        self.plugin.select_group(chosen)

        groups = {group["id"]: group for group in store.list_groups()}
        self.assertEqual(
            (groups[chosen]["last_message_sender"], groups[chosen]["last_message_preview"],
             groups[chosen]["last_message_at_ms"], groups[chosen]["member_count"]),
            ("架构师", latest["content"], latest["created_at_ms"], 2),
        )
        self.assertIsNone(groups[empty]["last_message_at_ms"])
        self.assertEqual(groups[empty]["member_count"], 0)
        sidebar = self.render()["left_sidebar"]
        header = find_ui(sidebar, key="sidebar-header")
        new_group = find_ui(header, action_id="new_group")
        self.assertEqual((new_group["icon"], new_group["tone"], new_group["size"]), ("plus", "ghost", "xs"))
        self.assertTrue(new_group["icon_only"])
        workspace_a = find_ui(sidebar, key="workspace-ws")
        workspace_b = find_ui(sidebar, key="workspace-second")
        self.assertEqual(find_ui(workspace_a, value="工作区")["style"], "caption")
        self.assertEqual(find_ui(workspace_b, value="工具库")["tone"], "muted")
        self.assertEqual(
            {node["payload"]["group_id"] for node in walk_ui(workspace_a) if node.get("action_id") == "select_group"},
            {chosen, empty},
        )
        active_card = find_ui(workspace_b, key=f"group-{busy}")
        self.assertEqual(find_ui(active_card, kind="dot")["tone"], "info")
        self.assertTrue(find_ui(active_card, kind="badge", tone="danger"))
        empty_card = find_ui(workspace_a, key=f"group-{empty}")
        self.assertEqual(find_ui(empty_card, value="暂无消息")["tone"], "muted")
        self.assertEqual(find_ui(empty_card, kind="badge")["tone"], "danger")
        chosen_card = find_ui(workspace_a, key=f"group-{chosen}")
        self.assertEqual(chosen_card["surface"], "accent")
        self.assertFalse(chosen_card.get("border"))
        for card, name in ((active_card, "工具维护"), (empty_card, "待办"), (chosen_card, "研发")):
            self.assertEqual(find_ui(card, kind="avatar")["name"], name)
        self.assertTrue(find_ui(chosen_card, value="架构师：先补固定底栏 再核对间距")["truncate"])
        self.assertFalse(any(node.get("value") == "2人" for node in walk_ui(chosen_card)))

        self.assertEqual(chosen_card["node_style"]["bg"], "$tint.selected")
        self.assertNotIn("translate_y", chosen_card["node_style"]["hover"])
        search = find_ui(header, key="group-search")
        self.assertTrue(search["emit_on_change"])
        for query, target in (("工具维护", busy), ("固定底栏", chosen)):
            self.click(search, "search_groups", slot="left_sidebar", value=query)
            results = self.render()["left_sidebar"]
            self.assertEqual([n["payload"]["group_id"] for n in walk_ui(results)
                              if n.get("action_id") == "select_group"], [target])

    def test_main_view_separates_header_scroll_and_fixed_composer(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        store.add_member(group_id, "架构师", "runner", is_lead=True)
        store.add_member(group_id, "开发", "runner")
        self.plugin.select_group(group_id)
        roots = self.render()
        main, header = roots["main_view"], roots["main_header"]
        self.assertEqual((main["key"], main["kind"], main["grow"], main["gap"]),
                         ("main-root", "column", True, "none"))
        scroll, dock = main["children"]
        self.assertFalse(any(node.get("key") in {"topic-tab-bar", "topic-tabs"} for node in walk_ui(main)))
        strip, = header["children"]
        actions = roots["header_tools"]
        self.assertEqual(strip["reorder_action_id"], "reorder_topics")
        self.assertEqual((strip["kind"], strip["key"]), ("tab_strip", "topic-tabs"))
        self.assertEqual(actions["kind"], "row")
        self.assertFalse(any(node.get("key") == "group-title" or node.get("value") == "研发"
                             for node in walk_ui(header)))
        self.assertEqual(strip["active_id"], self.plugin.topic_id)
        self.assertEqual([strip[f"{verb}_action_id"] for verb in ("select", "rename", "close", "add")],
                         ["select_topic", "rename_topic", "archive_topic", "new_topic"])
        self.assertEqual(strip["add_tooltip"], "新建并行话题")
        item, = strip["items"]
        self.assertEqual(item["id"], self.plugin.topic_id)
        self.assertFalse(item["closable"])
        self.assertEqual(item["label"], "新话题")
        self.assertFalse(any(node.get("key") == "chat-filter-bar" or node.get("action_id") == "select_member"
                             for node in walk_ui(main)))
        self.assertFalse(any(
            node.get("key") in {"track-rail", "track-focus-bar", "concurrent-runners"}
            or node.get("action_id") == "toggle_track_rail" for node in walk_ui(main)
        ))
        self.assertEqual((header["key"], header["direction"]), ("group-header", "row"))
        self.assertEqual((header["padding_x"], header["padding_y"]), ("md", "none"))
        self.assertFalse({"padding", "height", "min_height"} & header.keys())
        overview = find_ui(actions, key="member-overview")
        self.assertEqual((overview["padding_x"], overview["padding_y"]), ("sm", "xs"))
        self.assertFalse(any(node.get("action_id") == "open_history" for node in walk_ui(actions)))
        self.assertEqual(overview["action_id"], "view_options")
        self.assertTrue(overview["right_panel_trigger"])
        first, second = [node for node in walk_ui(overview) if node["kind"] == "avatar"]
        self.assertFalse(first.get("overlap"))
        self.assertTrue(second["overlap"])
        self.assertEqual({first["name"], second["name"]}, {"架构师", "开发"})
        self.assertIn("2", " ".join(node["value"] for node in walk_ui(overview) if node["kind"] == "text"))
        self.assertFalse(any(node.get("action_id") == "stop_group" for node in walk_ui(header)))
        self.assertEqual((scroll["key"], scroll["kind"], scroll["stick_to_bottom"]), ("chat_scroll", "chat_timeline", True))
        self.assertEqual(scroll["anchor_key"], f"group:{group_id}:{self.plugin.topic_id}")
        self.assertNotIn("max_width", scroll)
        self.assertEqual(dock["surface"], "tinted")
        self.assertEqual((dock["kind"], dock["input_key"]), ("chat_composer", ui.COMPOSER_KEY))

    def test_chat_dates_message_alignment_and_quotes(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        member = store.add_member(group_id, "架构师", "runner", model="model", is_lead=True)
        store.update_member(member["id"], session_id="arch-session")
        self.plugin.sessions["arch-session"] = {"id": "arch-session", "model": "model"}
        with patch("store.now_ms", side_effect=[
            int(local_time.timestamp() * 1000)
            for local_time in (
                datetime(2026, 11, 29, 18, 27), datetime(2026, 12, 1, 23, 59),
                datetime(2026, 12, 2, 0, 1), datetime(2026, 12, 2, 0, 2),
            )
        ]):
            user = store.append_message(group_id, "user", "你", "请总结")
            reply = store.append_message(
                group_id, "member", "架构师", "先补固定底栏", sender_id=member["id"],
                reply_to_msg_id=user["id"], session_id="arch-session", thinking_level="high",
            )
            bot = store.append_message(
                group_id, "bot", "Bot", "继续核对间距", reply_to_msg_id=reply["id"],
            )
            followup = store.append_message(group_id, "user", "你", "我来复核", reply_to_msg_id=user["id"])
        self.plugin.select_group(group_id)
        with patch("ui.datetime", wraps=datetime) as ui_clock:
            ui_clock.now.return_value = datetime(2026, 12, 2, 0, 3)
            main = self.render()["main_view"]
        flow = find_ui(main, key="chat_scroll")
        self.assertEqual(
            [node["label"] for node in walk_ui(flow) if node["kind"] == "badge"
             and node["label"] in {"11月29日", "昨天", "今天"}],
            ["11月29日", "昨天", "今天"],
        )

        user_card = find_ui(flow, key=f"msg-{user['id']}")
        self.assertEqual((user_card["kind"], user_card["role"], find_ui(user_card, key="body")["kind"],
                          find_ui(user_card, key="body")["text"], user_card["timestamp"]),
                         ("chat_message", "user", "text", "请总结", "18:27"))
        self.assertNotIn("sender", user_card)
        for message, tone, timestamp in ((reply, "accent", "23:59"), (bot, "bot", "00:01")):
            card = find_ui(flow, key=f"msg-{message['id']}")
            self.assertEqual((card["sender"]["avatar_tone"], card["timestamp"], find_ui(card, key="body")["kind"],
                              find_ui(card, key="body")["text"]), (tone, timestamp, "markdown", message["content"]))
        member_card = find_ui(flow, key=f"msg-{reply['id']}")
        self.assertEqual(member_card["sender"]["model"], "model")
        self.assertEqual(member_card["sender"]["subtitle"], "high")
        self.assertEqual(member_card["sender"]["badges"], [{"label": "Lead", "tone": "accent"}])
        self.assertEqual(find_ui(member_card, action_id="open_session")["payload"]["session_id"], "arch-session")
        self.assertNotIn("directions", member_card)
        self.assertNotIn("reply_to", member_card)
        bot_card = find_ui(flow, key=f"msg-{bot['id']}")
        self.assertNotIn("directions", bot_card)
        self.assertNotIn("reply_to", bot_card)
        own_reply = find_ui(flow, key=f"msg-{followup['id']}")
        self.assertEqual(find_ui(own_reply, kind="quote")["label"], "请总结")

        self.click(user_card, "reply")
        composer = find_ui(self.render()["main_view"], kind="chat_composer")
        self.assertEqual(composer["reply_to"]["label"], "回复：请总结")

    def test_pending_controls_cycle_above_composer_and_reset_on_group_switch(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        other_group = store.create_group("运营", "ws")["id"]
        member = store.add_member(group_id, "架构师", "runner")
        store.update_member(member["id"], session_id="arch-session")
        self.plugin.select_group(group_id)
        self.plugin.handle_frame({"event": "core.approval_updated", "params": {
            "session_id": "arch-session",
            "approval": {
                "approval_id": "write", "session_id": "arch-session", "request_id": "req",
                "title": "确认写入", "detail": "release.md",
                "options": [{"id": "allow", "label": "允许一次", "allow": True}],
            },
        }})
        self.plugin.handle_frame({"event": "core.question_updated", "params": {
            "session_id": "arch-session",
            "question": {
                "question_id": "target", "session_id": "arch-session", "request_id": "req",
                "questions": [{
                    "id": "hostname", "prompt": "在哪个环境发布？",
                    "multi_select": False, "secret": False, "allow_custom": False,
                    "options": [{"value": "staging", "label": "测试环境"}],
                }, {
                    "id": "custom", "prompt": "补充发布选项",
                    "multi_select": True, "secret": True, "allow_custom": True,
                    "options": [{"value": "one", "label": "首选"}, {"value": "two", "label": "次选"}],
                }],
            },
        }})
        composer = find_ui(self.render()["main_view"], kind="chat_composer")
        approval, question = composer["controls"]
        self.assertEqual(composer["active_control_index"], 0)
        self.assertEqual((approval["actor"], approval["title"], approval["detail"]),
                         ("架构师", "确认写入", "release.md"))
        allow, deny = approval["options"]
        self.assertEqual(allow["payload"]["option_id"], "allow")
        self.assertIsNone(deny["payload"]["option_id"])
        self.action(allow["action_id"], **allow["payload"])
        request, = self.frames()
        self.assertEqual((request["method"], request["params"]), ("core.respond_approval", allow["payload"]))

        self.action(composer["next_control_action_id"], **composer["next_control_payload"])
        composer = find_ui(self.render()["main_view"], kind="chat_composer")
        self.assertEqual(composer["active_control_index"], 1)
        self.assertEqual(question["questions"][0]["options"], [{"value": "staging", "label": "测试环境"}])
        self.assertTrue(question["questions"][1]["multi_select"])
        self.assertTrue(question["questions"][1]["allow_custom"])
        self.assertTrue(question["questions"][1]["secret"])
        answers = [{"id": "hostname", "selected": ["staging"]},
                   {"id": "custom", "selected": ["one", "two"], "custom_text": "补充"}]
        self.action(question["submit_action_id"], **question["submit_payload"], answers=answers)
        request, = self.frames()
        self.assertEqual((request["method"], request["params"]),
                         ("core.answer_question", {**question["submit_payload"], "answers": answers}))
        self.plugin.handle_frame({"id": request["id"], "ok": False})
        self.frames()
        self.action(question["skip_action_id"], **question["skip_payload"])
        request, = self.frames()
        self.assertEqual((request["method"], request["params"]),
                         ("core.answer_question", {**question["skip_payload"], "answers": None}))

        self.plugin.select_group(other_group)
        self.plugin.select_group(group_id)
        composer = find_ui(self.render()["main_view"], kind="chat_composer")
        self.assertEqual(composer["active_control_index"], 0)
        self.action(composer["next_control_action_id"], **composer["next_control_payload"])
        first = self.plugin.topic_id
        self.tab_action(self.render()["main_header"], "add")
        roots = self.render()
        self.assertNotIn("controls", find_ui(roots["main_view"], kind="chat_composer"))
        tab = find_ui(roots["main_header"], key="topic-tabs")["items"][0]
        self.assertEqual(tab["dot_tone"], "warning")
        self.assertIn("待审批", tab["tooltip"])
        self.tab_action(roots["main_header"], "select", first)
        composer = find_ui(self.render()["main_view"], kind="chat_composer")
        self.assertEqual(composer["active_control_index"], 0)

    def test_empty_question_keeps_the_composer_and_recovery_actions(self):
        store = self.plugin.store
        group = store.create_group("研发", "ws")
        member = store.add_member(group["id"], "执行者", "runner")
        store.update_member(member["id"], session_id="empty-question-session")
        self.plugin.select_group(group["id"])
        self.plugin.handle_frame({"event": "core.question_updated", "params": {
            "session_id": "empty-question-session",
            "question": {"question_id": "empty", "session_id": "empty-question-session",
                         "request_id": "req", "message": "请查看执行器输出", "questions": []},
        }})

        composer = find_ui(self.render()["main_view"], kind="chat_composer")
        card, = composer["controls"]
        self.assertEqual((card["title"], card["questions"]), ("待处理提问", []))
        self.assertEqual(find_ui(card["extra_actions"][0], action_id="open_session")["payload"],
                         {"session_id": "empty-question-session"})
        self.action(card["skip_action_id"], **card["skip_payload"])
        request, = self.frames()
        self.assertEqual((request["method"], request["params"]),
                         ("core.answer_question", {**card["skip_payload"], "answers": None}))

    def test_stop_member_preserves_other_running_and_queued_members(self):
        store = self.plugin.store
        relay = self.plugin.orchestrator
        group_id = store.create_group("研发", "ws")["id"]
        self.plugin.select_group(group_id)
        members = {}
        for key, name in (("a", "开发"), ("b", "审查"), ("c", "验收")):
            member = store.add_member(group_id, name, "runner")
            session_id = f"session-{key}"
            members[key] = member["id"]
            store.update_member(member["id"], session_id=session_id)
            self.plugin.sessions[session_id] = {"id": session_id, "status": "idle", "thinking_level": "high"}
        a, b, c = (members[key] for key in ("a", "b", "c"))
        store.append_message(group_id, "member", "审查", "@验收", sender_id=b, mentions=["验收"])
        for key, name in (("a", "开发"), ("b", "审查")):
            relay.post_message(group_id, f"@{name} 开始")
            prompt, = self.frames()
            self.assertEqual((prompt["method"], prompt["params"]["session_id"]), ("core.send_prompt", f"session-{key}"))
            self.reply(prompt, {"request_id": f"request-{key}"})
            self.expect_notification_sync()
        active_a, active_b = relay.turns[(self.plugin.topic_id, a)], relay.turns[(self.plugin.topic_id, b)]
        serial = relay.post_message(group_id, "@all 逐个汇报")["relay_run_id"]
        queued_a = relay.post_message(group_id, "@开发 后续检查", delivery_mode="queue")["relay_run_id"]
        queued, = self.frames()
        self.assertEqual(queued["method"], "core.submit_follow_up")
        self.reply(queued, {"outcome": "queued", "queued_id": "queued-a"})
        self.assertEqual([entry["member_id"] for entry in store.get_run(serial)["pending_queue"]], [a, b, c])
        self.assertEqual(len(relay.queued_for_member(group_id, a)), 2)
        self.plugin.handle_frame({"event": "core.approval_updated", "params": {
            "session_id": "session-b", "approval": {
                "approval_id": "review", "session_id": "session-b", "request_id": "request-b",
                "title": "确认审核", "options": [],
            },
        }})

        roots = self.render()
        main, header = roots["main_view"], roots["main_header"]
        context, overview = roots["header_tools"]["children"]
        self.assertEqual(context["kind"], "context_actions")
        self.assertEqual((overview["key"], overview["action_id"]), ("member-overview", "view_options"))
        self.assertFalse(any(node.get("action_id") == "stop_group" for node in walk_ui(header)))
        find_ui(overview, kind="dot", tone="info", size=6, pulse=True)
        card_a = find_ui(main, key=f"msg-{active_a.message_id}")
        card_b = find_ui(main, key=f"msg-{active_b.message_id}")
        self.assertIn({"label": "生成中", "tone": "info", "dot": True}, card_a["sender"]["badges"])
        self.assertIn({"label": "待审批", "tone": "warning", "dot": True}, card_b["sender"]["badges"])
        filters = self.open_roster()
        self.assertIn("待审批", find_ui(filters, key=f"select-member-{b}")["tooltip"])
        self.assertIn("排队中", find_ui(filters, key=f"select-member-{c}")["tooltip"])
        self.surface("view_options", "panel")
        stage = self.render()["right_panel"]
        self.assertIn("$status.warning", {cmd.get("stroke") for cmd in find_ui(stage, kind="vector")["commands"]})
        for member_id, tone in ((a, "info"), (b, "warning")):
            status = find_ui(filters, key=f"select-member-{member_id}")
            self.assertEqual(find_ui(status, kind="dot")["tone"], tone)
            self.assertEqual(find_ui(status, kind="dot")["pulse"], member_id == a)
        self.switch_tab("members")
        card = self.render()["command_tab"]
        stops = [node["payload"]["member_id"] for node in walk_ui(card) if node.get("action_id") == "stop_member"]
        self.assertEqual(stops, [a, b, c])
        row = find_ui(card, key=f"panel-member-{a}")
        self.action("select_member", slot="right_panel", member_id=a)
        self.click(self.render()["right_panel"], "mention_member", slot="right_panel")
        self.assertEqual(self.plugin.composer_draft, f"@{store.get_member(a)['display_name']} ")
        self.click(row, "stop_member", slot="command_tab")
        removed, cancelled = self.frames()
        self.assertEqual((removed["method"], removed["params"]),
                         ("core.remove_queued", {"session_id": "session-a", "queued_id": "queued-a"}))
        self.assertEqual((cancelled["method"], cancelled["params"]),
                         ("core.cancel_request", {"request_id": "request-a"}))
        self.assertEqual(store.get_message(active_a.message_id)["status"], "cancelled")
        self.assertEqual(store.get_message(active_b.message_id)["status"], "streaming")
        self.assertEqual({turn.member_id for turn in relay.turns.values()}, {b})
        self.assertEqual([entry["member_id"] for entry in store.get_run(serial)["pending_queue"]], [b, c])
        self.assertEqual(store.get_run(queued_a)["pending_queue"], [])
        roots = self.render()
        main = roots["main_view"]
        self.assertFalse(any(node.get("action_id") == "stop_group" for node in walk_ui(roots["main_header"])))
        find_ui(find_ui(roots["header_tools"], key="member-overview"), kind="dot", pulse=True)
        stops = [node for node in walk_ui(main) if node.get("action_id") == "stop_member"]
        self.assertEqual(stops, [])
        self.assertEqual([node["payload"]["member_id"] for node in walk_ui(roots["command_tab"])
                          if node.get("action_id") == "stop_member"], [b, c])

        self.plugin.handle_frame({"event": "core.approval_updated", "params": {
            "session_id": "session-b", "approval": None,
        }})
        for request_id, next_member in (("request-b", "b"), ("serial-b", "c")):
            self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
                "session_id": "session-b", "request_id": request_id,
                "kind": {"type": "assistant_delta", "text": "检查完成"},
            }}})
            self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
                "session_id": "session-b", "request_id": request_id,
                "kind": {"type": "completed", "summary": "完成"},
            }}})
            frames = self.frames()
            prompt, = [frame for frame in frames if frame["method"] == "core.send_prompt"]
            for frame in frames:
                if frame["method"] == "core.update_session":
                    self.assertEqual(frame["params"], {
                        "session_id": "session-b", "unread": False, "unread_request_id": request_id,
                    })
                    self.reply(frame, {})
            self.assertEqual((prompt["method"], prompt["params"]["session_id"]),
                             ("core.send_prompt", f"session-{next_member}"))
            self.reply(prompt, {"request_id": f"serial-{next_member}"})
            self.expect_notification_sync()
        self.assertEqual({turn.member_id for turn in relay.turns.values()}, {c})

        self.plugin.handle_frame({"event": "core.session_updated", "params": {
            "session": {"id": "session-a", "status": "running"},
        }})
        _, frames = self.mcp_call("stop_group_relay", group_id=group_id, topic_id=self.plugin.topic_id)
        self.assertEqual([(frame["method"], frame["params"]) for frame in frames if "method" in frame], [
            ("core.cancel_request", {"request_id": "serial-c"}),
            ("core.cancel_session", {"session_id": "session-a"}),
        ])

    def test_long_messages_reach_runner_and_render_with_compact_session_title(self):
        group_id = self.plugin.store.create_group("研发", "ws")["id"]
        self.plugin.store.add_member(group_id, "审查", "runner")
        self.plugin.select_group(group_id)
        content = "@ALL @审查\n这是 标题\n" + "甲" * 6200 + "尾"
        self.action("send", group_id=group_id, inputs={"composer_input": content})
        created, = self.frames()
        self.assertEqual(created["method"], "core.create_session")
        self.assertEqual(created["params"]["title"], "这是 标题 " + "甲" * 33 + "…")
        self.reply(created, {"id": "session-review"})
        prompt = next(frame["params"]["prompt"] for frame in self.frames() if frame["method"] == "core.send_prompt")
        self.assertTrue(prompt.endswith(f"[你] {content}"))
        card = find_ui(self.render()["main_view"], kind="chat_message", role="user")
        self.assertEqual(find_ui(card, key="body")["text"], content)

    def test_session_tag_opens_only_its_non_archived_group(self):
        store = self.plugin.store
        other = store.create_group("运营", "ws")["id"]
        group_id = store.create_group("研发", "ws")["id"]
        topic_id = store.get_group(group_id)["topic_id"]
        member = store.add_member(group_id, "开发", "runner")
        store.update_member(member["id"], session_id="dev-session")
        self.plugin.select_group(other)
        self.plugin.sync_session_tags()
        request, = self.frames()
        tag, = request["params"]["tags"]
        self.assertEqual(tag, {"session_id": "dev-session", "item": {
            "id": "agent-group", "label": "研发 · 开发", "tooltip": "群聊：研发 · 开发",
            "icon": "messages-square", "tone": "info", "action_id": "open_group",
            "payload": {"group_id": group_id, "topic_id": topic_id},
        }})
        frame = {"event": "ui.action", "params": {
            "source": "session_tag", "slot": None, "action_id": "open_group", "payload": tag["item"]["payload"],
        }}
        self.plugin.handle_frame(frame)
        self.assertEqual(self.plugin.group_id, group_id)
        focus, scope, navigate = self.frames()
        self.assertEqual(scope["method"], "app.set_view_scope")
        self.assertEqual(scope["params"]["scope_id"], "topic:" + self.plugin.topic_id)
        self.assertEqual(focus["method"], "app.set_view_context")
        self.assertEqual(focus["params"], {"workspace_id": "ws", "session_id": None, "runner_ids": ["runner"]})
        self.assertEqual((navigate["method"], navigate["params"]), ("app.navigate", {"view": "plugin:agent-group"}))
        store.update_group(group_id, archived=True)
        self.plugin.select_group(other)
        self.plugin.handle_frame(frame)
        self.assertEqual(self.plugin.group_id, other)
        self.assertEqual(self.frames(), [{
            "event": "app.toast", "params": {"message": "目标群聊或话题已不可用", "tone": "warning"},
        }])

    def test_notification_sync_retries_latest_failure_and_ignores_stale_failure(self):
        self.assertEqual(self.initial_routes["params"]["items"], [])
        gid, sid, rid = self.start_bound_group_turn()
        active, = self.frames()
        self.assertEqual(active["params"]["items"][0]["request_id"], rid)
        self.plugin.handle_frame({"id": self.initial_routes["id"], "ok": False})
        self.plugin.sync_session_notifications()
        self.assertEqual(self.frames(), [])
        self.plugin.handle_frame({"id": active["id"], "ok": False})
        self.session_event(sid, rid, "prompt", sender="local")
        self.assertEqual(self.expect_notification_sync(), active["params"]["items"])
        self.plugin.sync_session_notifications()
        self.assertEqual(self.frames(), [])
        self.session_event(sid, "console", "prompt", sender="local")
        self.assertEqual(self.expect_notification_sync(), [])
        self.session_event(sid, rid, "cancelled")
        self.session_event(sid, "console", "completed")
        self.assertEqual(self.frames(), [])
        self.action("send", group_id=gid, value="再执行")
        sent, = self.frames()
        self.reply(sent, {"request_id": "next"})
        item, = self.expect_notification_sync()
        self.assertEqual((item["session_id"], item["request_id"]), (sid, "next"))

    @patch("store.now_ms", return_value=0)
    def test_sidebar_order_follows_only_creation_and_lead_messages(self, _clock):
        store = self.plugin.store
        relay = self.plugin.orchestrator
        a, b = [store.create_group(name, "ws")["id"] for name in ("甲", "乙")]
        leads = {gid: store.add_member(gid, "规划", "runner", is_lead=True)["id"] for gid in (a, b)}
        worker = store.add_member(a, "开发", "runner")["id"]

        def check(*expected):
            groups = store.list_groups()
            self.assertEqual([g["id"] for g in groups], list(expected))
            sidebar = ui.build_left_sidebar(groups, self.plugin.workspaces, None, set(), 0)
            rows = find_ui(sidebar, key="workspace-ws")["children"][1:]
            self.assertEqual([row["payload"]["group_id"] for row in rows], list(expected))

        check(b, a)
        for gid, other in ((a, b), (b, a)):
            relay.post_message(gid, "进度", "member", leads[gid])
            check(gid, other)
        message = store.append_message(a, "member", "开发", sender_id=worker, status="streaming")
        store.append_message_delta(message["id"], "进度")
        store.flush_message_deltas()
        check(b, a)
        store.update_message(message["id"], status="completed")
        relay.post_message(a, "完成", "member", worker)
        store.update_topic(message["topic_id"], title="新标题")
        check(b, a)
        c = store.create_group("丙", "ws")["id"]
        check(c, b, a)
        self.assertEqual(dict(store.connection.execute("SELECT id, lead_activity_at_ms FROM groups")),
                         {a: 2, b: 3, c: 4})

    def test_lead_post_empty_completion_images_and_reset(self):
        gid, sid, rid = self.start_bound_group_turn()
        store = self.plugin.store
        tid = self.plugin.topic_id
        member = store.member_for_session(sid)
        self.plugin.set_visible(False)
        _, frames = self.mcp_call("post_group_message", caller=sid, group_id=gid, content="  " + "字" * 125 + "\n尾行")
        notice, = [f for f in frames if f.get("method") == "app.notify"]
        self.assertEqual(notice["params"], {
            "title": "开发 发来消息", "subtitle": store.session_tags()[sid]["label"], "body": "字" * 120,
            "action_id": "open_group", "payload": {"group_id": gid, "topic_id": tid, "session_id": sid},
            "suppress_when_view_active": True,
        })
        self.plugin.handle_frame({"id": notice["id"], "ok": False, "error": {"code": "unavailable"}})
        self.assertEqual(self.frames(), [])
        self.plugin.orchestrator.post_message(gid, "", "member", member["id"], images=[PNG])
        image, = self.frames()
        self.assertEqual(image["params"]["body"], "[图片]")
        self.session_event(sid, rid, "completed")
        self.assertEqual(self.expect_notification_sync(), [])
        self.plugin.orchestrator.reset_member(member["id"])
        sent, = self.frames()
        self.assertEqual(sent["method"], "core.send_prompt")
        self.reply(sent, {"request_id": "reset"})
        self.session_event(sid, "reset", "assistant_delta", text="摘要")
        self.session_event(sid, "reset", "completed")
        self.assertFalse(any(f.get("method") == "app.notify" for f in self.frames()))
        self.assertIsNone(store.member_for_session(sid))
        self.assertEqual(store.get_topic(tid)["unread_count"], 2)

    def test_lead_post_then_terminal_only_notifies_for_new_completed_text(self):
        self.plugin.set_visible(False)
        for status in ("failed", "cancelled", "completed"):
            with self.subTest(status=status):
                gid, sid, rid = self.start_bound_group_turn(group_name=status)
                self.mcp_call("post_group_message", caller=sid, group_id=gid, content="进度")
                self.session_event(sid, rid, "assistant_delta", text="  \n结果\n说明")
                self.session_event(sid, rid, status)
                bodies = [f["params"]["body"] for f in self.frames() if f.get("method") == "app.notify"]
                self.assertEqual(bodies, ["结果"] if status == "completed" else [])
                self.assertEqual(self.plugin.store.get_group(gid)["unread_count"], 1 + len(bodies))

    def test_two_active_topics_switch_and_complete(self):
        gid, sid, rid = self.start_bound_group_turn()
        store = self.plugin.store
        first = self.plugin.topic_id
        second = store.create_topic(gid, "新话题")["id"]
        mid = store.member_for_session(sid)["id"]
        store.update_member(mid, session_id="second")
        self.plugin.sessions["second"] = {**self.plugin.sessions[sid], "id": "second"}
        self.plugin.select_group(gid, second)
        self.action("send", group_id=gid, value="并发任务")
        sent = next(f for f in self.frames() if f.get("method") == "core.send_prompt")
        self.reply(sent, {"request_id": "r2"})

        def flags():
            sync, = [f for f in self.frames() if f.get("method") == "ui.set_session_notifications"]
            return {item["payload"]["topic_id"]: item["suppress_when_view_active"]
                    for item in sync["params"]["items"]}

        self.assertEqual(flags(), {first: False, second: True})
        self.plugin.select_group(store.create_group("其他群", "ws")["id"])
        self.assertEqual(flags(), {first: False, second: False})
        self.plugin.select_group(gid, first)
        self.assertEqual(flags(), {first: True, second: False})
        for session, request, visible in (("second", "r2", False), (sid, rid, True)):
            self.session_event(session, request, "assistant_delta", text="完成")
            self.session_event(session, request, "completed")
            notice, = [f["params"] for f in self.frames() if f.get("method") == "app.notify"]
            self.assertEqual(notice["suppress_when_view_active"], visible)
        self.assertEqual([store.get_topic(t)["unread_count"] for t in (first, second)], [0, 1])

    def test_idle_lead_change_preserves_old_unread_and_routes_next_request(self):
        store = self.plugin.store
        group = store.create_group("轮值", "ws")
        gid, tid = group["id"], group["topic_id"]
        self.plugin.set_visible(False)
        self.plugin.select_group(gid)
        old = store.add_member(gid, "原负责人", "runner", is_lead=True)
        new = store.add_member(gid, "新负责人", "runner")
        for member, sid in ((old, "old"), (new, "new")):
            store.update_member(member["id"], session_id=sid)
            self.plugin.sessions[sid] = {"id": sid, "status": "idle", "thinking_level": "high"}
        self.plugin.dirty_unread_sessions[tid] = {"old": None}
        store.add_topic_unread(tid)
        _, frames = self.mcp_call("update_group", group_id=gid, lead_member_id=new["id"])
        self.assertFalse(any(f.get("method") in ("ui.set_session_notifications", "core.update_session")
                             for f in frames))
        self.assertEqual({sid: tag["is_lead"] for sid, tag in store.session_tags().items()},
                         {"old": False, "new": True})
        relay = self.plugin.orchestrator
        relay._control_updated("approval", "old", {"approval_id": "a", "request_id": "console"})
        relay._control_updated("approval", "old", None)
        relay.post_message(gid, "旧负责人进度", "member", old["id"])
        self.assertFalse(any(f.get("method") in ("app.notify", "core.update_session") for f in self.frames()))
        self.assertEqual(self.plugin.dirty_unread_sessions[tid], {"old": None})
        self.assertEqual(store.get_topic(tid)["unread_count"], 1)
        relay.post_message(gid, "新任务")
        sent, = self.frames()
        self.reply(sent, {"request_id": "next"})
        item, = self.expect_notification_sync()
        self.assertEqual((item["session_id"], item["suppress_events"]), ("new", ["completed"]))

    def test_non_lead_background_terminal_and_delayed_controls(self):
        self.plugin.set_visible(False)
        for status in ("completed", "failed"):
            gid, sid, rid = self.start_bound_group_turn(group_name=status, is_lead=False)
            self.assertEqual(self.expect_notification_sync(), [{
                "session_id": sid, "request_id": rid,
                "suppress_events": ["completed", "failed", "question", "approval"],
            }])
            relay = self.plugin.orchestrator
            relay.post_message(gid, "外部消息", "bot")
            relay.post_message(gid, "进度", "member", self.plugin.store.member_for_session(sid)["id"])
            if status == "failed":
                for kind in ("approval", "question"):
                    relay._control_updated(kind, sid, {f"{kind}_id": kind, "request_id": rid})
            self.session_event(sid, rid, "assistant_delta", text="执行中")
            self.session_event(sid, rid, status)
            frames = self.frames()
            self.assertFalse(any(f.get("method") == "app.notify" for f in frames))
            if status == "failed":
                self.assertFalse(any(f.get("method") == "core.update_session" for f in frames))
                relay._control_updated("approval", sid, None)
                self.assertEqual(self.unread_updates(), [])
                relay._control_updated("question", sid, None)
                frames = self.frames()
            clear, = [f["params"] for f in frames if f.get("method") == "core.update_session"]
            self.assertEqual(clear, {"session_id": sid, "unread": False, "unread_request_id": rid})
            self.assertEqual(self.plugin.store.get_group(gid)["unread_count"], 0)
            self.session_event(sid, "console", "prompt", sender="local")
            relay._control_updated("approval", sid, {"approval_id": "a", "request_id": "console"})
            self.session_event(sid, "console", "completed")
            relay._control_updated("approval", sid, None)
            self.assertEqual(self.unread_updates(), [])

    def test_session_notifications_sync_lifecycle(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        topic_id = store.get_group(group_id)["topic_id"]
        member = store.add_member(group_id, "开发", "runner", is_lead=True)
        self.plugin.sessions["s-1"] = {"id": "s-1", "status": "idle", "model": "model", "thinking_level": "high"}
        store.update_member(member["id"], session_id="s-1")
        self.plugin.select_group(group_id)

        def last_notifications():
            self.plugin.flush_render()
            matches = [f["params"]["items"] for f in self.frames() if f.get("method") == "ui.set_session_notifications"]
            return matches[-1] if matches else None

        self.plugin.sync_session_tags()
        self.assertIsNone(last_notifications())
        self.plugin.orchestrator._group_requests["s-1"] = (group_id, "r1")
        self.plugin.sync_session_notifications()
        self.assertEqual(last_notifications(), [{
            "session_id": "s-1", "request_id": "r1", "action_id": "open_group",
            "suppress_events": ["completed"], "suppress_when_view_active": True,
            "payload": {"group_id": group_id, "topic_id": topic_id, "session_id": "s-1"},
            "subtitle": "研发 · 开发",
        }])

        # 有多个话题时，标题生成后自动通过 session_tags_dirty 同步新 subtitle
        store.create_topic(group_id, "另一话题")
        store.select_topic(group_id, topic_id)
        self.plugin.generate_topic_title(group_id, topic_id, "实现通知路由")
        config_req = self.title_config_request()
        self.reply(config_req, {"enabled": True})
        title_req = next(f for f in self.frames() if f.get("method") == "core.generate_session_title")
        self.reply(title_req, {"title": "通知路由"})
        self.assertEqual(last_notifications(), [{
            "session_id": "s-1", "request_id": "r1", "action_id": "open_group",
            "suppress_events": ["completed"], "suppress_when_view_active": True,
            "payload": {"group_id": group_id, "topic_id": topic_id, "session_id": "s-1"},
            "subtitle": "研发 · 通知路由 · 开发",
        }])

        # 空白 label 不上报 subtitle 字段
        tags = store.session_tags()
        tags["s-1"]["label"] = "   "
        with patch.object(store, "session_tags", return_value=tags):
            self.plugin.sync_session_tags()
            item, = last_notifications()
            self.assertNotIn("subtitle", item)

        # 删除会话后清空路由
        self.plugin.handle_frame({"event": "core.session_deleted", "params": {"session_id": "s-1"}})
        self.assertEqual(last_notifications(), [])

        # 重新绑定会话后再次上报，归档群聊后清空路由
        store.update_member(member["id"], session_id="s-2")
        self.plugin.orchestrator._group_requests["s-2"] = (group_id, "r2")
        self.plugin.sync_session_tags()
        self.assertEqual(last_notifications(), [{
            "session_id": "s-2", "request_id": "r2", "action_id": "open_group",
            "suppress_events": ["completed"], "suppress_when_view_active": True,
            "payload": {"group_id": group_id, "topic_id": topic_id, "session_id": "s-2"},
            "subtitle": "研发 · 通知路由 · 开发",
        }])
        self.action("archive_group", group_id=group_id)
        dialog = next(f for f in self.frames() if f.get("method") == "ui.show_dialog")
        self.reply(dialog, {"submitted": True, "values": {}})
        self.assertEqual(last_notifications(), [])

    def test_notification_open_group_switches_reopens_and_clears_unread(self):
        store = self.plugin.store
        self.plugin.workspaces["ws2"] = {"id": "ws2", "name": "工作区二", "path": "/tmp/ws2"}
        other = store.create_group("运营", "ws")["id"]
        group_id = store.create_group("研发", "ws2")["id"]
        member = store.add_member(group_id, "开发", "runner")
        archived_topic = member["topic_id"]
        store.update_member(member["id"], session_id="arch-session")
        self.plugin.sessions["arch-session"] = {
            "id": "arch-session", "status": "idle", "unread": True, "model": "model", "thinking_level": "high",
        }
        store.append_message(group_id, "member", "开发", "旧话题消息", topic_id=archived_topic, session_id="arch-session")
        active_topic = store.create_topic(group_id, "当前话题")["id"]
        active_exec = store.get_execution(member["id"], None, topic_id=active_topic)
        store.update_execution(active_exec, session_id="active-session")
        self.plugin.sessions["active-session"] = {
            "id": "active-session", "status": "idle", "unread": True, "model": "model", "thinking_level": "high",
        }
        store.archive_topic(group_id, archived_topic)
        store.add_topic_unread(archived_topic)
        store.add_topic_unread(active_topic)
        self.plugin.dirty_unread_sessions.setdefault(archived_topic, {})["arch-session"] = "req-arch"
        self.plugin.dirty_unread_sessions.setdefault(active_topic, {})["active-session"] = "req-active"

        # 从其他视图（后台）点击通知：重开已归档话题、切换群聊并同步 view_context
        self.plugin.select_group(other)
        self.slot_visible("main_view", False)
        self.frames()
        self.plugin.handle_frame({"event": "ui.action", "params": {
            "source": "notification", "slot": None, "action_id": "open_group",
            "payload": {"group_id": group_id, "topic_id": archived_topic, "session_id": "arch-session"},
        }})
        self.assertEqual(self.plugin.group_id, group_id)
        self.assertEqual(self.plugin.topic_id, archived_topic)
        self.assertEqual(store.get_topic(archived_topic)["status"], "active")
        focus, scope, navigate = self.frames()
        self.assertEqual(scope["method"], "app.set_view_scope")
        self.assertEqual(scope["params"]["scope_id"], "topic:" + self.plugin.topic_id)
        self.assertEqual(focus["method"], "app.set_view_context")
        self.assertEqual(focus["params"], {"workspace_id": "ws2", "session_id": None, "runner_ids": ["runner"]})
        self.assertEqual((navigate["method"], navigate["params"]), ("app.navigate", {"view": "plugin:agent-group"}))
        # 宿主切入 plugin:agent-group 可见后清理目标话题与会话未读
        self.slot_visible("main_view", True)
        self.assertEqual(store.get_topic(archived_topic)["unread_count"], 0)
        cleared = [f["params"] for f in self.frames() if f.get("method") == "core.update_session"]
        self.assertEqual(cleared, [{"session_id": "arch-session", "unread": False, "unread_request_id": "req-arch"}])

        # 已在 plugin:agent-group 内点击另一个话题的通知：立即切换并清理未读
        self.plugin.handle_frame({"event": "ui.action", "params": {
            "source": "notification", "slot": None, "action_id": "open_group",
            "payload": {"group_id": group_id, "topic_id": active_topic, "session_id": "active-session"},
        }})
        self.assertEqual(self.plugin.topic_id, active_topic)
        self.assertEqual(store.get_topic(active_topic)["unread_count"], 0)
        frames = self.frames()
        self.assertEqual([f["params"] for f in frames if f.get("method") == "core.update_session"],
                         [{"session_id": "active-session", "unread": False, "unread_request_id": "req-active"}])
        self.assertTrue(any(f.get("method") == "app.navigate"
                            and f["params"] == {"view": "plugin:agent-group"} for f in frames))

    def test_open_group_falls_back_to_session_or_warns_on_errors(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        other_group = store.create_group("运营", "ws")["id"]
        other_topic = store.get_group(other_group)["topic_id"]
        archived_group = store.create_group("归档群", "ws")["id"]
        archived_group_topic = store.get_group(archived_group)["topic_id"]
        store.update_group(archived_group, archived=True)
        member = store.add_member(group_id, "开发", "runner")
        topic_id = member["topic_id"]
        self.plugin.sessions["fallback-session"] = {
            "id": "fallback-session", "status": "idle", "model": "model", "thinking_level": "high",
        }
        self.plugin.select_group(other_group)
        self.frames()

        def trigger(payload):
            self.plugin.handle_frame({"event": "ui.action", "params": {
                "source": "notification", "slot": None, "action_id": "open_group", "payload": payload,
            }})

        # 1. 群聊已归档 / 不存在 / 话题已删除 / 话题归属不匹配 -> 自动回退 open_session
        for payload in (
            {"group_id": archived_group, "topic_id": archived_group_topic, "session_id": "fallback-session"},
            {"group_id": "missing-group", "topic_id": "missing-topic", "session_id": "fallback-session"},
            {"group_id": group_id, "topic_id": "deleted-topic", "session_id": "fallback-session"},
            {"group_id": group_id, "topic_id": other_topic, "session_id": "fallback-session"},
        ):
            trigger(payload)
            self.assertEqual(self.plugin.group_id, other_group)
            nav, = [f for f in self.frames() if f.get("method") == "app.navigate"]
            self.assertEqual(nav["params"], {"view": "command", "session_id": "fallback-session"})

        # 2. store.reopen_topic 抛出 ValueError 时不崩溃并回退 open_session
        second_topic = store.create_topic(group_id, "第二个话题")["id"]
        store.append_message(group_id, "user", "你", "保留", topic_id=topic_id)
        store.archive_topic(group_id, topic_id)
        original_reopen = store.reopen_topic

        def fail_reopen(*_args, **_kwargs):
            raise ValueError("模拟重开失败")

        store.reopen_topic = fail_reopen
        try:
            trigger({"group_id": group_id, "topic_id": topic_id, "session_id": "fallback-session"})
            nav, = [f for f in self.frames() if f.get("method") == "app.navigate"]
            self.assertEqual(nav["params"], {"view": "command", "session_id": "fallback-session"})
        finally:
            store.reopen_topic = original_reopen

        # 3. app.navigate 返回失败回执 -> 回退 open_session
        trigger({"group_id": group_id, "topic_id": second_topic, "session_id": "fallback-session"})
        nav = next(f for f in self.frames() if f.get("method") == "app.navigate")
        self.plugin.handle_frame({"id": nav["id"], "ok": False, "error": {"message": "视图不可用"}})
        fallback_nav, = [f for f in self.frames() if f.get("method") == "app.navigate"]
        self.assertEqual(fallback_nav["params"], {"view": "command", "session_id": "fallback-session"})

        # 4. 回退时原会话也已不可用 -> 触发明确 warning toast
        trigger({"group_id": archived_group, "topic_id": archived_group_topic, "session_id": "gone-session"})
        self.assertEqual(self.frames(), [{
            "event": "app.toast", "params": {"message": "原会话已不可用", "tone": "warning"},
        }])
        trigger({"group_id": group_id, "topic_id": second_topic, "session_id": "gone-session"})
        nav = next(f for f in self.frames() if f.get("method") == "app.navigate")
        self.plugin.handle_frame({"id": nav["id"], "ok": False, "error": {"message": "视图不可用"}})
        self.assertEqual(self.frames(), [{
            "event": "app.toast", "params": {"message": "原会话已不可用", "tone": "warning"},
        }])

        # 5. 无 session_id 时触发 warning toast
        trigger({"group_id": "missing-group"})
        self.assertEqual(self.frames(), [{
            "event": "app.toast", "params": {"message": "目标群聊或话题已不可用", "tone": "warning"},
        }])
        trigger({"group_id": group_id, "topic_id": second_topic, "session_id": "   "})
        nav = next(f for f in self.frames() if f.get("method") == "app.navigate")
        self.plugin.handle_frame({"id": nav["id"], "ok": False, "error": {"message": "视图不可用"}})
        self.assertEqual(self.frames(), [{
            "event": "app.toast", "params": {"message": "视图不可用", "tone": "warning"},
        }])

    def test_notification_fallback_opens_bound_member_session_without_blocking_on_option_sync(self):
        store = self.plugin.store
        group_id = store.create_group("归档研发群", "ws")["id"]
        topic_id = store.get_group(group_id)["topic_id"]
        member = store.add_member(group_id, "开发", "runner", model="model", thinking_level="high")
        store.update_member(member["id"], session_id="bound-session")
        self.plugin.sessions["bound-session"] = {
            "id": "bound-session", "status": "running", "model": "model", "thinking_level": "low",
        }
        store.update_group(group_id, archived=True)
        self.frames()

        def trigger_notification():
            self.plugin.handle_frame({"event": "ui.action", "params": {
                "source": "notification", "slot": None, "action_id": "open_group",
                "payload": {"group_id": group_id, "topic_id": topic_id, "session_id": "bound-session"},
            }})

        # 1. 已绑定成员会话运行中且存在待同步选项（thinking_level 不同）时，通知降级直接导航，不被同步挂起
        trigger_notification()
        frames = self.frames()
        self.assertFalse(any(f.get("method") == "core.update_session" for f in frames))
        nav, = [f for f in frames if f.get("method") == "app.navigate"]
        self.assertEqual(nav["params"], {"view": "command", "session_id": "bound-session"})

        # 2. 即使此前已有待同步选项且 core.update_session 失败，通知降级仍立即发出 app.navigate
        self.plugin.sessions["bound-session"]["status"] = "idle"
        self.plugin.orchestrator.sync_session_options("bound-session")
        sync_req, = [f for f in self.frames() if f.get("method") == "core.update_session"]
        self.plugin.handle_frame({"id": sync_req["id"], "ok": False, "error": {"message": "设置同步失败"}})
        self.frames()

        trigger_notification()
        frames = self.frames()
        self.assertFalse(any(f.get("method") == "core.update_session" for f in frames))
        nav, = [f for f in frames if f.get("method") == "app.navigate"]
        self.assertEqual(nav["params"], {"view": "command", "session_id": "bound-session"})

    def test_history_pages_preserve_bodies_when_the_combined_view_exceeds_a_frame(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        messages = [
            store.append_message(group_id, "user", "你", f"{index} " + "正文" * 75_000)
            for index in range(5)
        ]
        self.plugin.select_group(group_id)
        main = self.render()["main_view"]
        bodies = [find_ui(find_ui(main, key=f"msg-{message['id']}"), key="body")["text"] for message in messages[1:]]
        self.assertNotIn(f"msg-{messages[0]['id']}", {node.get("key") for node in walk_ui(main)})
        self.assertEqual(bodies, [message["content"] for message in messages[1:]])
        self.click(main, "load_earlier")
        earlier = self.render()["main_view"]
        self.assertEqual(find_ui(find_ui(earlier, key=f"msg-{messages[0]['id']}"), key="body")["text"], messages[0]["content"])

    def test_startup_tags_exclude_sessions_deleted_while_offline(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        for name, session_id in (("开发", "active"), ("审查", "deleted")):
            member = store.add_member(group_id, name, "runner")
            store.update_member(member["id"], session_id=session_id)

        output = io.StringIO()
        restarted = AgentGroupPlugin(output)
        params = self.initial_frame["params"]
        restarted.initialize({
            **params,
            "snapshot": {**params["snapshot"], "sessions": [{"id": "active", "unread": True}]},
        })
        self.addCleanup(restarted.store.close)
        requests = [json.loads(line) for line in output.getvalue().splitlines()]
        tags = next(frame["params"]["tags"] for frame in requests if frame["method"] == "ui.set_session_tags")
        self.assertEqual([tag["session_id"] for tag in tags], ["active"])
        self.assertIsNone(restarted.store.member_for_session("deleted"))
        self.assertEqual([frame["params"] for frame in requests if frame["method"] == "core.update_session"],
                         [{"session_id": "active", "unread": False}])

    def test_startup_and_group_selection_clear_only_associated_existing_sessions_once(self):
        store = self.plugin.store
        primary = store.create_group("研发", "ws")["id"]
        other = store.create_group("运营", "ws")["id"]
        for group_id, sid in ((primary, "main"), (other, "other")):
            member = store.add_member(group_id, "主槽", "runner")
            store.update_member(member["id"], session_id=sid)
        multi = store.add_member(primary, "并发成员", "runner", max_concurrency=2)
        for slot, sid in ((1, "slot"), (2, "deleted")):
            instance = store.get_or_create_instance(multi["id"], slot)
            store.update_instance(instance["id"], session_id=sid)
        read = store.add_member(primary, "已读", "runner")
        store.update_member(read["id"], session_id="read")
        for sid in ("slot", "historic", "deleted"):
            store.append_message(primary, "member", "成员", "消息", session_id=sid)

        output = io.StringIO()
        restarted = AgentGroupPlugin(output)
        self.addCleanup(lambda: restarted.store.close())
        params = self.initial_frame["params"]
        restarted.initialize({
            **params,
            "app": {"active_view": "command"},
            "snapshot": {**params["snapshot"], "sessions": [
                {"id": sid, "unread": sid != "read"}
                for sid in ("main", "slot", "historic", "other", "unrelated", "read")
            ]},
        })

        def updates():
            frames = [json.loads(line) for line in output.getvalue().splitlines()]
            output.seek(0)
            output.truncate()
            return [frame["params"] for frame in frames if frame.get("method") == "core.update_session"]

        self.assertEqual(updates(), [])
        restarted.select_group(primary)
        self.assertEqual(updates(), [])
        restarted.set_visible(True)
        self.assertEqual(updates(), [{"session_id": sid, "unread": False} for sid in ("main", "slot")])
        restarted.select_group(primary)
        self.assertEqual(updates(), [])
        restarted.select_group(other)
        self.assertEqual(updates(), [{"session_id": "other", "unread": False}])

    def start_bound_group_turn(self, *, group_name="研发", is_lead=True):
        store = self.plugin.store
        group_id = store.create_group(group_name, "ws")["id"]
        member = store.add_member(group_id, "开发", "runner", model="model", thinking_level="high", is_lead=is_lead)
        sid = f"session-{group_name}"
        store.update_member(member["id"], session_id=sid)
        self.plugin.sessions[sid] = {"id": sid, "status": "completed", "model": "model", "thinking_level": "high"}
        self.plugin.select_group(group_id)
        self.action("send", group_id=group_id, value="继续研发" if is_lead else "@开发 继续研发")
        request = next(frame for frame in self.frames() if frame.get("method") == "core.send_prompt")
        request_id = f"request-{group_name}"
        self.reply(request, {"request_id": request_id})
        self.session_event(sid, request_id, "prompt", sender=request["params"]["sender"])
        return group_id, sid, request_id

    def session_event(self, session_id, request_id, event_type, **data):
        self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
            "session_id": session_id, "request_id": request_id, "kind": {"type": event_type, **data},
        }}})

    def unread_updates(self):
        return [frame for frame in self.frames() if frame.get("method") == "core.update_session"
                and frame["params"].get("unread") is False]

    def test_only_group_control_and_terminal_events_clear_session_unread(self):
        group_id, sid, request_id = self.start_bound_group_turn()
        self.session_event(sid, "unrelated", "failed")
        self.assertEqual(self.unread_updates(), [])
        for kind in ("approval", "question"):
            def control(value):
                self.plugin.handle_frame({"event": f"core.{kind}_updated", "params": {
                    "session_id": sid, kind: value,
                }})

            control({f"{kind}_id": kind, "request_id": "unrelated"})
            control(None)
            self.assertEqual(self.unread_updates(), [])
            control({f"{kind}_id": kind, "request_id": request_id})
            self.assertEqual(self.unread_updates(), [])
            control(None)
            request, = self.unread_updates()
            self.assertEqual(request["params"], {
                "session_id": sid, "unread": False, "unread_request_id": request_id,
            })
            self.reply(request, {})
        self.session_event(sid, request_id, "assistant_delta", text="完成研发")
        self.session_event(sid, request_id, "completed")
        request, = self.unread_updates()
        self.assertEqual(request["params"], {
            "session_id": sid, "unread": False, "unread_request_id": request_id,
        })
        self.reply(request, {})
        self.session_event(sid, request_id, "completed")
        self.assertEqual(self.unread_updates(), [])
        self.assertNotIn(self.plugin.topic_id, self.plugin.dirty_unread_sessions)

        self.plugin.set_visible(False)
        group_id, sid, request_id = self.start_bound_group_turn(group_name="后台研发")
        self.session_event(sid, request_id, "failed", message="失败")
        self.assertEqual(self.unread_updates(), [])
        self.assertEqual(self.plugin.dirty_unread_sessions, {self.plugin.topic_id: {sid: request_id}})
        self.plugin.set_visible(True)
        request, = self.unread_updates()
        self.assertEqual(request["params"], {
            "session_id": sid, "unread": False, "unread_request_id": request_id,
        })
        self.reply(request, {})
        self.assertEqual(self.plugin.dirty_unread_sessions, {})

    def test_steer_on_running_startup_session_without_original_prompt(self):
        cases = []
        sessions = []
        for is_lead in (False, True):
            for prompt_first in (False, True):
                sid = f"running-{is_lead}-{prompt_first}"
                gid = self.plugin.store.create_group(sid, "ws")["id"]
                member = self.plugin.store.add_member(gid, "开发", "runner", is_lead=is_lead)
                self.plugin.store.update_member(member["id"], session_id=sid)
                sessions.append({"id": sid, "status": "running", "thinking_level": "high", "unread": True})
                cases.append((gid, sid, prompt_first))

        self.plugin = AgentGroupPlugin(self.output, lambda: self.now)
        params = self.initial_frame["params"]
        self.plugin.handle_frame({"event": "host.init", "params": {
            **params, "snapshot": {**params["snapshot"], "sessions": sessions},
        }})
        self.addCleanup(self.plugin.store.close)
        relay = self.plugin.orchestrator
        startup = self.frames()
        self.assertFalse(any(f.get("method") == "core.update_session" for f in startup))
        self.assertEqual(self.plugin.dirty_unread_sessions, {})
        for gid, sid, prompt_first in cases:
            with self.subTest(session=sid):
                self.plugin.select_group(gid)
                rid = f"console-{sid}"
                self.assertNotIn(sid, relay._observed_requests)
                with patch.object(self.plugin, "track_session_unread", wraps=self.plugin.track_session_unread) as track:
                    post = relay.post_message(gid, "@开发 补充", delivery_mode="steer")
                    request, = self.frames()
                    self.assertEqual(request["method"], "core.submit_follow_up")
                    result = {"outcome": "steered", "request_id": rid}
                    if not prompt_first:
                        self.reply(request, result)
                    self.session_event(sid, rid, "prompt", sender=request["params"]["sender"])
                    self.session_event(sid, rid, "assistant_delta", text="已处理")
                    self.assertNotIn(sid, relay._group_requests)
                    self.assertEqual(self.frames(), [])
                    if prompt_first:
                        self.reply(request, result)
                    self.assertEqual(post["dispatches"][0]["delivery"], "steered")
                    self.assertNotIn(sid, relay._group_requests)
                    self.session_event(sid, rid, "completed")
                    track.assert_not_called()
                self.assertFalse(any(f.get("method") in ("ui.set_session_notifications", "core.update_session")
                                     for f in self.frames()))
                self.assertEqual(self.plugin.store.list_messages(gid)[-1]["content"], "已处理")

    def test_unobserved_running_session_steer_can_start_new_group_request(self):
        store = self.plugin.store
        gid = store.create_group("研发", "ws")["id"]
        member = store.add_member(gid, "开发", "runner")
        store.update_member(member["id"], session_id="sid")
        self.plugin.select_group(gid)
        self.plugin.handle_frame({"event": "core.session_updated", "params": {
            "session": {"id": "sid", "status": "running", "thinking_level": "high"},
        }})
        self.plugin.orchestrator.post_message(gid, "@开发 补充", delivery_mode="steer")
        request, = self.frames()
        self.session_event("sid", "fresh", "prompt", sender=request["params"]["sender"])
        self.assertEqual(self.frames(), [])
        self.reply(request, {"outcome": "started", "request_id": "fresh"})
        rule, = self.expect_notification_sync()
        self.assertEqual(rule["request_id"], "fresh")
        self.session_event("sid", "fresh", "completed")
        clear, = self.unread_updates()
        self.assertEqual(clear["params"]["unread_request_id"], "fresh")

    def test_group_steer_on_console_request_never_claims_notifications_or_unread(self):
        store = self.plugin.store
        relay = self.plugin.orchestrator
        for is_lead in (False, True):
            for order in ("prompt_first", "steered_first", "started_first"):
                with self.subTest(is_lead=is_lead, order=order):
                    sid = f"{is_lead}-{order}"
                    gid = store.create_group(sid, "ws")["id"]
                    member = store.add_member(gid, "开发", "runner", is_lead=is_lead)
                    store.update_member(member["id"], session_id=sid)
                    self.plugin.sessions[sid] = {"id": sid, "status": "running", "thinking_level": "high"}
                    self.plugin.select_group(gid)
                    rid = f"console-{sid}"
                    self.session_event(sid, rid, "prompt", sender="local")
                    with patch.object(self.plugin, "track_session_unread", wraps=self.plugin.track_session_unread) as track:
                        for text in ("首次插话", "再次插话"):
                            relay.post_message(gid, f"@开发 {text}", delivery_mode="steer")
                            follow_up, = self.frames()
                            self.assertEqual(follow_up["method"], "core.submit_follow_up")
                            outcome = "started" if order == "started_first" and text == "首次插话" else "steered"
                            result = {"outcome": outcome, "request_id": rid}
                            if order != "prompt_first":
                                self.reply(follow_up, result)
                            self.session_event(sid, rid, "prompt", sender=follow_up["params"]["sender"])
                            if order == "prompt_first":
                                self.reply(follow_up, result)
                            self.assertNotIn(sid, relay._group_requests)
                            self.session_event(sid, rid, "prompt", sender="local")
                            self.assertNotIn(sid, relay._group_requests)
                            self.assertEqual(self.frames(), [])
                        self.session_event(sid, rid, "assistant_delta", text="插话结果")
                        self.session_event(sid, rid, "completed")
                        track.assert_not_called()
                    self.assertFalse(any(f.get("method") in ("ui.set_session_notifications", "core.update_session")
                                         for f in self.frames()))
                    self.assertEqual(store.list_messages(gid)[-1]["status"], "completed")
                    reply, = [m for m in store.list_messages(gid) if m["sender_type"] == "member"]
                    self.assertEqual(reply["content"], "插话结果")
                    self.assertIsNone(reply["turn_segment"])

    def test_hidden_segment_redirects_anchor_reply_and_ignores_stale_patch(self):
        gid, sid, rid = self.start_bound_group_turn(is_lead=False)
        plugin = self.plugin
        store = plugin.store
        turn, = plugin.orchestrator.turns.values()
        first_id = turn.message_id
        plugin.locate_message(store.get_message(first_id))
        self.render()
        self.action("reply", msg_id=first_id)
        self.session_event(sid, rid, "assistant_delta", text=" ")
        self.session_event(sid, rid, "prompt", sender="local")
        self.session_event(sid, rid, "prompt", sender="local")
        self.assertEqual(plugin.reply_to_msg_id, turn.message_id)
        self.assertEqual(plugin.window_anchor, turn.message_id)
        self.assertEqual(store.count_messages(gid), 2)
        self.assertEqual([m["id"] for m in store.list_streaming_messages(gid)], [turn.message_id])
        page, _ = plugin.centered_messages(store.get_message(first_id))
        self.assertEqual(page[-1]["id"], turn.message_id)
        self.assertEqual(plugin.centered_messages(None), ([], False))
        plugin.window_anchor = first_id
        main = self.render()["main_view"]
        self.assertEqual(plugin.window_anchor, turn.message_id)
        self.assertNotIn(first_id, plugin.displayed)
        find_ui(main, key=f"msg-{turn.message_id}")
        plugin.patch_ids.add(first_id)
        self.session_event(sid, rid, "assistant_delta", text="确认")
        plugin.flush_render()
        self.assertEqual([f["params"]["key"] for f in self.frames() if f.get("method") == "ui.render_patch"],
                         [f"msg-{turn.message_id}"])

    def test_segment_capability_and_wave_use_latest_visible_reply(self):
        gid, sid, rid = self.start_bound_group_turn(is_lead=False)
        relay = self.plugin.orchestrator
        turn, = relay.turns.values()
        self.session_event(sid, rid, "assistant_delta", text="初稿")
        steer = relay.post_message(gid, "@开发 修改", delivery_mode="steer")
        follow, = [f for f in self.frames() if f.get("method") == "core.submit_follow_up"]
        self.reply(follow, {"outcome": "steered", "request_id": rid})
        pending = find_ui(self.render()["main_view"], key=f"msg-{steer['id']}")
        self.assertIn({"kind": "status", "detail": "正在注入当前回复…"}, pending["blocks"])
        self.session_event(sid, rid, "prompt", sender=follow["params"]["sender"])
        self.session_event(sid, rid, "assistant_delta", text="修订稿")
        main = self.render()["main_view"]
        self.assertNotIn("正在注入当前回复", str(main))
        wave = find_ui(main, key=f"relay-wave-{turn.run_id}")
        self.assertNotIn("已完成", str(wave))
        find_ui(wave, kind="badge", label="1 进行中")
        first_id, last_id = turn.segment_message_ids
        for msg_id in (first_id, last_id):
            card = find_ui(main, key=f"msg-{msg_id}")
            self.assertNotIn("segment", card["source_turn"])
            self.assertNotIn("segment", find_ui(card, kind="turn_stream"))
        self.assertIn("已接续插话", find_ui(main, key=f"msg-{first_id}")["sender"]["subtitle"])
        self.assertFalse(any(b["kind"] == "quote" for b in find_ui(main, key=f"msg-{last_id}")["blocks"]))
        self.session_event(sid, rid, "completed")
        self.plugin.store.close()
        self.initial_frame["params"]["capabilities"] = ["turn_stream_segment"]
        self.plugin.handle_frame(self.initial_frame)
        self.addCleanup(self.plugin.store.close)
        main = self.render()["main_view"]
        for index, msg_id in enumerate((first_id, last_id)):
            card = find_ui(main, key=f"msg-{msg_id}")
            self.assertEqual(card["source_turn"]["segment"], index)
            self.assertEqual(find_ui(card, kind="turn_stream")["segment"], index)
        find_ui(find_ui(main, key=f"relay-wave-{turn.run_id}"), kind="text", value="· 1 已完成")
        old_page = self.plugin.store.list_messages(gid, before_id=last_id)
        self.assertNotIn("已完成", str(ui._build_message_list(
            old_page, members_by_id={}, references={}, member_states={}, expanded_messages=set(), today=datetime.now().date(),
        )))

    def test_multi_target_steer_waits_for_confirmation_or_queue_and_uses_runner_tooltips(self):
        store, relay = self.plugin.store, self.plugin.orchestrator
        group = store.create_group("并行", "ws")
        gid = group["id"]
        for name, native in (("甲", True), ("乙", False)):
            self.plugin.runners[name] = {**self.plugin.runners["runner"], "id": name, "supports_steer": native}
            member = store.add_member(gid, name, name)
            store.update_member(member["id"], session_id=name)
            self.plugin.sessions[name] = {"id": name, "status": "running", "thinking_level": "high"}
        self.plugin.select_group(gid)
        for text, tooltip in (("@甲", "插话（支持实时纠正）"), ("@乙", "插话（打断并续聊）"),
                              ("@甲 @乙", "插话（按执行器实时纠正或打断续聊）")):
            self.plugin.composer_draft = text
            self.plugin.group_changed(gid)
            self.assertEqual(find_ui(self.render()["main_view"], key="composer-send")["tooltip"], tooltip)
        post = relay.post_message(gid, "@甲 @乙 更新", delivery_mode="steer")
        requests = {f["params"]["session_id"]: f for f in self.frames() if f.get("method") == "core.submit_follow_up"}
        self.reply(requests["甲"], {"outcome": "steered", "request_id": "active"})
        self.reply(requests["乙"], {"outcome": "queued", "queued_id": "next"})
        self.assertIn("正在注入当前回复", str(self.render()["main_view"]))
        self.session_event("甲", "active", "prompt", sender=requests["甲"]["params"]["sender"])
        main = self.render()["main_view"]
        self.assertNotIn("正在注入当前回复", str(find_ui(main, key=f"msg-{post['id']}")))
        self.assertIn("排队中", str(main))

    def test_console_steer_on_same_request_preserves_group_unread_tracking(self):
        group_id, sid, request_id = self.start_bound_group_turn()
        self.plugin.set_visible(False)
        self.session_event(sid, request_id, "prompt", sender="local", text="原生插话")
        self.assertEqual(self.plugin.orchestrator._group_requests[sid], (group_id, request_id))
        route, = self.expect_notification_sync()
        self.assertEqual((route["session_id"], route["request_id"]), (sid, request_id))
        self.assertEqual(self.plugin.dirty_unread_sessions, {self.plugin.topic_id: {sid: request_id}})
        self.assertEqual(self.unread_updates(), [])
        self.plugin.set_visible(True)
        read_steer, = self.unread_updates()
        self.assertEqual(read_steer["params"]["unread_request_id"], request_id)
        self.reply(read_steer, {})
        self.session_event(sid, request_id, "assistant_delta", text="响应原生插话")
        self.session_event(sid, request_id, "completed")
        read_result, = self.unread_updates()
        self.assertEqual(read_result["params"], {
            "session_id": sid, "unread": False, "unread_request_id": request_id,
        })
        reply = self.plugin.store.list_messages(group_id)[-1]
        self.assertEqual((reply["content"], reply["status"]), ("响应原生插话", "completed"))

    def test_console_prompt_with_new_request_revokes_active_group_request(self):
        group_id, sid, request_id = self.start_bound_group_turn()
        self.plugin.set_visible(False)
        self.session_event(sid, "independent", "prompt", sender="local")
        self.assertNotIn(self.plugin.topic_id, self.plugin.dirty_unread_sessions)
        self.session_event(sid, request_id, "cancelled")
        self.session_event(sid, "independent", "completed")
        self.plugin.set_visible(True)
        self.assertEqual(self.unread_updates(), [])

    def test_stopped_group_turn_clears_unread_on_host_cancellation(self):
        group_id, sid, request_id = self.start_bound_group_turn()
        self.plugin.orchestrator.stop(group_id)
        self.assertEqual(self.unread_updates(), [])
        self.assertFalse(self.plugin.orchestrator.turns)
        self.session_event(sid, request_id, "prompt", sender="local")
        self.session_event(sid, request_id, "cancelled")
        request, = self.unread_updates()
        self.assertEqual(request["params"], {
            "session_id": sid, "unread": False, "unread_request_id": request_id,
        })
        self.reply(request, {})
        self.assertEqual(self.plugin.dirty_unread_sessions, {})

    def test_switching_topics_clears_only_selected_session_unread(self):
        group_id, sid, request_id = self.start_bound_group_turn()
        store = self.plugin.store
        first = self.plugin.topic_id
        self.tab_action(self.render()["main_header"], "add")
        second = self.plugin.topic_id
        self.assertNotEqual(first, second)
        self.session_event(sid, request_id, "assistant_delta", text="旧话题回复")
        self.session_event(sid, request_id, "completed")
        self.assertEqual(self.unread_updates(), [])
        self.assertEqual(store.get_topic(first)["unread_count"], 1)
        self.assertEqual(store.get_topic(second)["unread_count"], 0)
        header = self.render()["main_header"]
        first_tab = find_ui(header, key="topic-tabs")["items"][0]
        self.assertEqual((first_tab["badge_tone"], first_tab["badge"]), ("danger", "1"))
        self.assertIn("1 条未读", first_tab["tooltip"])
        self.tab_action(header, "select", first)
        update, = self.unread_updates()
        self.assertEqual(update["params"], {"session_id": sid, "unread": False, "unread_request_id": request_id})
        self.assertEqual(store.get_topic(first)["unread_count"], 0)
        self.assertIn(sid, store.active_group_session_ids(group_id, topic_id=first))

    def test_independent_prompt_on_bound_session_discards_pending_group_unread(self):
        self.plugin.set_visible(False)
        group_id, sid, request_id = self.start_bound_group_turn()
        self.session_event(sid, request_id, "assistant_delta", text="群聊回复")
        self.session_event(sid, request_id, "completed")
        self.assertEqual(self.plugin.dirty_unread_sessions, {self.plugin.topic_id: {sid: request_id}})
        self.session_event(sid, "independent", "prompt", sender="local")
        self.session_event(sid, "independent", "assistant_delta", text="独立回复")
        self.session_event(sid, "independent", "completed")
        self.plugin.set_visible(True)
        self.assertIn(sid, self.plugin.store.active_group_session_ids(group_id))
        self.assertEqual(self.plugin.dirty_unread_sessions, {})
        self.assertEqual(self.unread_updates(), [])

    def test_failed_unread_write_retries_until_an_independent_prompt(self):
        _, sid, request_id = self.start_bound_group_turn()
        self.session_event(sid, request_id, "assistant_delta", text="群聊回复")
        self.session_event(sid, request_id, "completed")
        request, = self.unread_updates()
        self.plugin.handle_frame({"id": request["id"], "ok": False, "error": {"code": "unavailable"}})
        self.plugin.set_visible(False)
        self.plugin.set_visible(True)
        retry, = self.unread_updates()
        self.assertEqual(retry["params"], request["params"])

        self.session_event(sid, "independent", "prompt", sender="local")
        self.plugin.handle_frame({"id": retry["id"], "ok": False, "error": {"code": "unavailable"}})
        self.plugin.set_visible(False)
        self.plugin.set_visible(True)
        self.assertEqual(self.unread_updates(), [])
        self.assertEqual(self.plugin.dirty_unread_sessions, {})

    def test_failed_clear_from_old_request_keeps_the_new_request_id(self):
        group_id, sid, request_id = self.start_bound_group_turn()
        self.session_event(sid, request_id, "assistant_delta", text="第一轮回复")
        self.session_event(sid, request_id, "completed")
        old_clear, = self.unread_updates()
        self.assertEqual(old_clear["params"]["unread_request_id"], request_id)

        self.plugin.set_visible(False)
        self.action("send", group_id=group_id, value="开始下一轮")
        sent, = self.frames()
        self.assertEqual(sent["method"], "core.send_prompt")
        next_request = "next-request"
        self.reply(sent, {"request_id": next_request})
        self.session_event(sid, next_request, "prompt", sender=sent["params"]["sender"])
        self.plugin.handle_frame({"id": old_clear["id"], "ok": False, "error": {"code": "unavailable"}})
        self.assertEqual(self.plugin.dirty_unread_sessions, {self.plugin.topic_id: {sid: next_request}})

        self.plugin.set_visible(True)
        current_clear, = self.unread_updates()
        self.assertEqual(current_clear["params"], {
            "session_id": sid, "unread": False, "unread_request_id": next_request,
        })
        self.reply(current_clear, {})

    def test_timeline_indexes_the_current_topic_and_pages_to_unloaded_messages(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        old = store.append_message(group_id, "user", "你", "旧话题消息")
        topic = store.create_topic(group_id)["id"]
        messages = [store.append_message(group_id, "user", "你", f"消息 {index}")
                    for index in range(14)]
        self.plugin.select_group(group_id)
        timeline = find_ui(self.render()["main_view"], kind="chat_timeline")
        self.assertEqual(timeline["anchor_key"], f"group:{group_id}:{topic}")
        visible_keys = {item["key"] for item in timeline["items"]}
        unloaded = timeline["minimap"][0]
        self.assertFalse(unloaded["loaded"])
        self.assertNotIn(unloaded["id"], visible_keys)
        self.assertNotIn(f"msg-{old['id']}", visible_keys)
        self.assertIn(f"msg-{messages[-1]['id']}", visible_keys)
        self.assertTrue(all(marker["id"] in visible_keys for marker in timeline["minimap"][1:]))
        self.action(unloaded["on_jump_unloaded_action_id"], **unloaded["on_jump_unloaded_payload"])
        paged = find_ui(self.render()["main_view"], kind="chat_timeline")
        self.assertEqual(paged["anchor_key"], timeline["anchor_key"])
        self.assertTrue(find_ui(paged, key=unloaded["id"]))
        self.assertTrue(next(marker for marker in paged["minimap"] if marker["id"] == unloaded["id"]).get("loaded", True))

    def test_switching_groups_preserves_paged_topic_until_an_explicit_reset(self):
        store = self.plugin.store
        group_a = store.create_group("群 A", "ws")["id"]
        group_b = store.create_group("群 B", "ws")["id"]
        for index in range(1, 34):
            store.append_message(group_a, "user", "你", f"A-{index:02}")
        store.append_message(group_b, "user", "你", "B-01")
        self.plugin.select_group(group_a)
        timeline = find_ui(self.render()["main_view"], kind="chat_timeline")
        original_key = timeline["anchor_key"]
        for _ in range(2):
            unloaded = timeline["minimap"][0]
            self.assertFalse(unloaded["loaded"])
            self.action(unloaded["on_jump_unloaded_action_id"], **unloaded["on_jump_unloaded_payload"])
            timeline = find_ui(self.render()["main_view"], kind="chat_timeline")
            self.assertTrue(find_ui(timeline, key=unloaded["id"]))
        saved_items = [item["key"] for item in timeline["items"]]
        self.assertTrue(find_ui(timeline, text="A-13"))

        self.plugin.select_group(group_b)
        other = find_ui(self.render()["main_view"], kind="chat_timeline")
        self.assertNotEqual(other["anchor_key"], original_key)
        self.assertTrue(find_ui(other, text="B-01"))
        self.plugin.select_group(group_a)
        restored = find_ui(self.render()["main_view"], kind="chat_timeline")
        self.assertEqual(restored["anchor_key"], original_key)
        self.assertEqual([item["key"] for item in restored["items"]], saved_items)

        self.action("load_latest", group_id=group_a)
        latest = find_ui(self.render()["main_view"], kind="chat_timeline")
        self.assertNotEqual(latest["anchor_key"], original_key)
        self.assertFalse(any(item.get("content") == "A-13" for item in latest["items"]))
        self.assertTrue(find_ui(latest, text="A-33"))

    def test_switching_groups_restores_a_byte_capped_history_cursor(self):
        store = self.plugin.store
        group_a = store.create_group("群 A", "ws")["id"]
        group_b = store.create_group("群 B", "ws")["id"]
        messages = [
            store.append_message(group_a, "member", "执行者", f"{index} " + "正文" * 75_000)
            for index in range(12)
        ]
        self.plugin.select_group(group_a)
        timeline = find_ui(self.render()["main_view"], kind="chat_timeline")
        self.assertTrue(self.plugin.current_byte_capped)
        unloaded = timeline["minimap"][0]
        self.action(unloaded["on_jump_unloaded_action_id"], **unloaded["on_jump_unloaded_payload"])
        earlier = find_ui(self.render()["main_view"], kind="chat_timeline")
        cursor = self.plugin.before_id
        self.assertIsNotNone(cursor)
        self.assertTrue(find_ui(earlier, key=f"msg-{messages[5]['id']}"))
        self.assertFalse(earlier["stick_to_bottom"])
        self.plugin.select_group(group_b)
        self.render()
        self.plugin.select_group(group_a)
        self.assertEqual(self.plugin.before_id, cursor)
        self.assertTrue(self.plugin.current_byte_capped)
        restored = find_ui(self.render()["main_view"], kind="chat_timeline")
        self.assertEqual(restored["items"], earlier["items"])
        self.assertFalse(restored["stick_to_bottom"])

    def test_composer_preserves_live_draft_and_clears_on_both_submit_paths(self):
        group = self.plugin.store.create_group("研发", "ws")
        group_id = group["id"]
        self.plugin.store.add_member(group_id, "审查", "runner")
        self.plugin.store.add_member(group_id, "开发", "runner", model="model", is_lead=True)
        self.plugin.select_group(group_id)
        root = self.render()["main_view"]
        nodes = {node.get("key"): node for node in walk_ui(root)}
        scroll = nodes["chat_scroll"]
        self.assertEqual((scroll["kind"], scroll["stick_to_bottom"]), ("chat_timeline", True))
        composer = nodes["composer_input"]
        self.assertEqual((composer["rows"], composer["max_rows"]), (1, 5))
        self.assertTrue(composer["submit_on_enter"])
        self.assertTrue(composer["emit_on_change"])
        self.assertEqual(nodes["composer-send"]["include_input_keys"], ["composer_input"])
        completion, = composer["completions"]
        self.assertEqual(completion["trigger"], "@")
        items = {item["value"]: item for item in completion["items"]}
        self.assertEqual({value: item["label"] for value, item in items.items()},
                         {"审查": "审查", "开发": "开发", "all": "全体成员"})
        self.assertEqual((items["开发"]["detail"], items["开发"]["badge"]), ("model", "Lead"))
        self.assertFalse({"detail", "badge"} & items["审查"].keys())
        self.assertTrue(all(value is not None for item in items.values() for value in item.values()))
        self.assertFalse(any(node.get("action_id") == "mention" for node in walk_ui(root)))
        self.action("send", group_id=group_id, inputs={"composer_input": "按钮发送"})
        after_button = find_ui(self.render()["main_view"], key="composer_input")
        self.assertEqual((after_button["value"], after_button["revision"]), ("", composer["revision"] + 1))
        first = next(row for row in self.plugin.store.list_messages(group_id) if row["sender_type"] == "user")
        self.action("reply", group_id=group_id, msg_id=first["id"])
        after_reply = find_ui(self.render()["main_view"], key="composer_input")
        self.assertEqual(after_reply["revision"], after_button["revision"])
        self.action(after_reply["action_id"], trigger="submit", value="回车发送")
        rows = [row for row in self.plugin.store.list_messages(group_id) if row["sender_type"] == "user"]
        self.assertEqual([row["content"] for row in rows], ["按钮发送", "@开发 回车发送"])
        self.assertEqual(rows[-1]["reply_to_msg_id"], first["id"])
        self.assertIsNone(self.plugin.reply_to_msg_id)
        after_enter = find_ui(self.render()["main_view"], key="composer_input")
        self.assertEqual((after_enter["value"], after_enter["revision"]), ("", composer["revision"] + 2))

    def test_image_composer_submits_both_payloads_and_mcp_keeps_attachment_metadata(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        self.plugin.select_group(group_id)
        main = self.render()["main_view"]
        textarea = find_ui(main, kind="chat_composer")
        self.assertTrue(textarea["allow_images"])
        picker = find_ui(textarea, pick_images_for_key=ui.COMPOSER_KEY)
        send = find_ui(textarea, key="composer-send")
        self.assertEqual(
            (picker["icon"], picker["icon_only"], picker["tooltip"], picker["pick_images_for_key"]),
            ("image", True, "添加图片", ui.COMPOSER_KEY),
        )
        self.assertNotIn("action_id", picker)
        self.assertEqual(
            (send["icon"], send["icon_only"], send["tooltip"], send["include_input_keys"], send["tone"]),
            ("arrow-up", False, "发送", [ui.COMPOSER_KEY], "primary"),
        )

        for index, (action, content, payload) in enumerate([
            (textarea["action_id"], "", {"trigger": "submit", "value": "", "images": [PNG]}),
            ("send", "请检查", {**send["payload"], "inputs": {ui.COMPOSER_KEY: "请检查"},
                               "input_images": {ui.COMPOSER_KEY: [PNG]}}),
        ], 1):
            self.action(action, **payload)
            views = self.render()
            message = store.list_messages(group_id)[-1]
            self.assertEqual(message["content"], content)
            self.assertEqual(find_ui(views["main_view"], key=ui.COMPOSER_KEY)["revision"], textarea["revision"] + index)
            card = find_ui(views["main_view"], key=f'msg-{message["id"]}')
            image, = find_ui(card, kind="images")["items"]
            self.assertEqual((image["alt"], image["media_type"]), ("截图.png", "image/png"))
            self.assertEqual(image["path"], message["images"][0]["path"])
            self.assertNotIn("data_base64", image)
            self.assertEqual(Path(image["path"]).read_bytes(), base64.b64decode(PNG["data_base64"]))
            self.assertFalse(find_ui(card, action_id="reply")["icon_only"])
            self.assertTrue(find_ui(views["left_sidebar"], value=f"你：[图片]{' ' + content if content else ''}"))

        picture = store.list_messages(group_id)[0]
        self.action("reply", msg_id=picture["id"])
        quote = find_ui(self.render()["main_view"], kind="chat_composer")["reply_to"]
        self.assertEqual((quote["label"], quote["cancel_action_id"]), ("回复：[图片]", "cancel_reply"))

        posted, _ = self.mcp_call("post_group_message", group_id=group_id, images=[PNG])
        message = posted["message"]
        path = message["images"][0]["path"]
        self.assertEqual(message["content"], f"[图片: 截图.png] {path}")
        self.assertEqual(message["images"][0]["filename"], "截图.png")
        self.assertNotIn("data_base64", message["images"][0])
        history, _ = self.mcp_call("read_group_messages", group_id=group_id, latest=True)
        self.assertEqual(history["messages"][-1], message)
        found, _ = self.mcp_call("search_group_messages", group_id=group_id, query="截图.png")
        self.assertEqual(len(found["messages"]), 3)
        self.assertIn({**message, "topic_ordinal": 1, "topic_label": store.get_topic(message["topic_id"])["title"]},
                      found["messages"])

    def test_late_image_submission_is_ignored_after_switching_group_or_topic(self):
        store = self.plugin.store
        original = store.create_group("原群", "ws")["id"]
        other = store.create_group("另一群", "ws")["id"]
        store.add_member(original, "开发", "runner")
        store.append_message(original, "user", "你", "旧话题的消息")
        self.plugin.select_group(original)
        view = self.render()["main_view"]
        enter = find_ui(view, key=ui.COMPOSER_KEY)["action_id"]
        send = find_ui(view, key="composer-send")
        attachment_dir = Path(self.directory.name) / "attachments"

        self.plugin.select_group(other)
        before = store.list_messages(original)
        self.action(enter, trigger="submit", value="旧群截图", images=[PNG])
        self.assertEqual(store.list_messages(original), before)
        self.assertEqual(store.list_messages(other), [])
        self.assertFalse(attachment_dir.exists())

        self.plugin.select_group(original)
        composer = find_ui(self.render()["main_view"], key=ui.COMPOSER_KEY)
        self.mcp_call("start_new_topic", group_id=original)
        before = store.list_messages(original)
        view = self.render()["main_view"]
        new_composer = find_ui(view, key=ui.COMPOSER_KEY)
        self.assertNotEqual(new_composer["action_id"], enter)
        self.assertEqual((new_composer["value"], new_composer["revision"]), ("", composer["revision"] + 1))
        self.assertNotEqual(find_ui(view, key="composer-send")["payload"], send["payload"])
        self.action(enter, trigger="submit", value="", images=[PNG])
        self.action("send", **send["payload"], input_images={ui.COMPOSER_KEY: [PNG]})
        self.assertEqual(self.plugin.composer_revision, new_composer["revision"])
        self.assertEqual(store.list_messages(original), before)
        self.assertFalse(attachment_dir.exists())

    def test_patches_wait_for_full_render_and_merge_stream_updates(self):
        group_id = self.plugin.store.create_group("研发", "ws")["id"]
        self.plugin.select_group(group_id)
        store = self.plugin.store
        older = store.append_message(group_id, "user", "你", "更早的消息")
        recent = store.append_message(group_id, "user", "你", "请检查")
        message = store.append_message(group_id, "member", "审查", status="streaming",
                                       reply_to_msg_id=recent["id"])
        cross = store.append_message(group_id, "member", "架构", status="streaming",
                                     reply_to_msg_id=older["id"])
        msg_id = message["id"]
        self.plugin.flush_render()
        full_render = self.frames()
        root = next(frame["params"]["root"] for frame in full_render if frame["params"].get("slot") == "main_view")
        cross_card = find_ui(root, key=f"msg-{cross['id']}")
        self.assertNotIn("directions", cross_card)
        self.assertEqual(find_ui(cross_card, kind="quote")["label"], "更早的消息")
        self.plugin.store.update_message(msg_id, content="初稿", tool_hint="读取文件")
        self.plugin.message_changed(group_id, msg_id)
        self.plugin.flush_render()
        self.assertEqual(self.frames(), [])
        for frame in full_render:
            self.reply(frame, {})
        self.plugin.flush_render()
        patch = self.frames()[0]
        self.assertEqual((patch["method"], patch["params"]["key"]), ("ui.render_patch", f"msg-{msg_id}"))
        self.assertIn("读取文件", json.dumps(patch, ensure_ascii=False))
        self.assertNotIn("reply_to", patch["params"]["node"])
        self.assertFalse(any(node.get("accent_bar") for node in walk_ui(patch["params"]["node"])))
        self.reply(patch, {})
        for content in ("中间内容", "最新内容"):
            self.plugin.store.update_message(msg_id, content=content)
            self.plugin.message_changed(group_id, msg_id)
        self.now += 0.10
        self.plugin.flush_render()
        self.assertEqual(self.frames(), [])
        self.now += 0.03
        self.plugin.flush_render()
        patch, = self.frames()
        self.assertIn("最新内容", json.dumps(patch, ensure_ascii=False))
        self.assertNotIn("中间内容", json.dumps(patch, ensure_ascii=False))

    def test_stream_deltas_render_before_batch_commit_and_flush_at_boundaries(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        member = store.add_member(group_id, "开发", "runner", is_lead=True)
        member_id = member["id"]
        store.update_member(member_id, session_id="group-session")
        self.plugin.select_group(group_id)
        trigger = store.append_message(group_id, "user", "你", "请检查")
        message = store.append_message(group_id, "member", "开发", sender_id=member_id,
                                       session_id="group-session", status="streaming")
        msg_id = message["id"]
        turn = Turn(member_id, group_id, "group-session", self.plugin.topic_id, request_id="request", started=True,
                    message_id=msg_id, trigger_id=trigger["id"])
        self.plugin.orchestrator.turns[turn.key] = turn
        self.render()

        def event(event_type, **fields):
            self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
                "session_id": turn.session_id, "request_id": turn.request_id,
                "kind": {"type": event_type, **fields},
            }}})

        with closing(sqlite3.connect(Path(self.directory.name) / "groups.db")) as disk:
            def persisted():
                return disk.execute("SELECT content, status FROM group_messages WHERE id = ?", (msg_id,)).fetchone()

            for text in ("第", "一批"):
                event("assistant_delta", text=text)
            self.assertEqual(persisted(), ("", "streaming"))
            self.plugin.flush_render()
            patch_frame, = self.frames()
            self.assertEqual(patch_frame["method"], "ui.render_patch")
            self.assertIn("第一批", json.dumps(patch_frame, ensure_ascii=False))
            self.reply(patch_frame, {})
            self.assertAlmostEqual(self.plugin.wait_seconds(), 0.5)
            self.now += 0.51
            self.plugin.poll_watchdog()
            self.assertEqual(persisted(), ("第一批", "streaming"))
            event("assistant_delta", text="工具前")
            event("tool_call", tool_name="读取")
            self.assertEqual(persisted(), ("第一批工具前", "streaming"))
            event("assistant_delta", text="失败前")
            event("failed", message="合成失败")
            self.assertEqual(persisted(), ("第一批工具前失败前", "failed"))
            final = store.append_message(group_id, "member", "开发", status="streaming")
            store.append_message_delta(final["id"], "退出前")
            self.assertFalse(self.plugin.handle_frame({"event": "host.shutdown", "params": {}}))
            self.assertEqual(disk.execute("SELECT content FROM group_messages WHERE id = ?", (final["id"],)).fetchone(),
                             ("退出前",))

    def test_hidden_slots_skip_build_and_restore_current_stream_on_reopen(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        self.plugin.select_group(group_id)
        self.render()
        for slot in ("main_header", "header_tools", "main_view", "right_panel"):
            self.slot_visible(slot, False)
        message = store.append_message(group_id, "member", "开发", status="streaming")
        store.append_message_delta(message["id"], "隐藏期间新增")
        self.plugin.group_changed(group_id)
        with patch.object(ui, "build_main_view") as main, patch.object(ui, "build_view_options") as panel:
            self.assertEqual(set(self.render()), {"left_sidebar"})
            main.assert_not_called()
            panel.assert_not_called()
        self.plugin.next_patch_at = self.now + 0.12
        self.slot_visible("main_view", True)
        roots = self.render()
        self.assertIn("隐藏期间新增", json.dumps(roots["main_view"], ensure_ascii=False))
        self.assertNotIn("right_panel", roots)
        self.slot_visible("right_panel", True)
        self.assertEqual(set(self.render()), {"right_panel"})

    def test_hidden_left_sidebar_skips_build_and_usage_events_do_not_drop_patches(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        member = store.add_member(group_id, "开发", "runner")
        store.update_member(member["id"], session_id="s-usage")
        self.plugin.sessions["s-usage"] = {"id": "s-usage", "status": "idle", "model": "m1"}
        self.plugin.select_group(group_id)
        self.render()

        # 1. left_sidebar 隐藏时，后台接力仅维持去重后的 ui.set_badge，不构建 left_sidebar。
        self.slot_visible("left_sidebar", False)
        store.append_message(group_id, "member", "开发", "后台更新", sender_id=member["id"])
        self.plugin.group_changed(group_id)
        with patch.object(ui, "build_left_sidebar") as build_sidebar:
            roots = self.render()
            self.assertNotIn("left_sidebar", roots)
            build_sidebar.assert_not_called()
        # 切回可见时补刷一次 left_sidebar。
        self.slot_visible("left_sidebar", True)
        with patch.object(ui, "build_left_sidebar", wraps=ui.build_left_sidebar) as build_sidebar:
            roots = self.render()
            self.assertIn("left_sidebar", roots)
            self.assertEqual(build_sidebar.call_count, 1)

        # 2. core.usage_updated 与仅 usage 微调的 core.session_updated 不触发 group_changed，也不丢弃 patch_ids。
        self.plugin.orchestrator.handle_event("core.session_updated", {
            "session": {"id": "s-usage", "status": "idle", "model": "m1"},
        })
        self.render()
        self.plugin.patch_ids.add(42)
        self.plugin.dirty_slots.clear()
        self.plugin.needs_render = False
        self.plugin.context_dirty = False
        with patch.object(self.plugin, "group_changed", wraps=self.plugin.group_changed) as changed:
            self.plugin.handle_frame({
                "event": "core.usage_updated",
                "params": {"session_id": "s-usage", "usage": {"context": {"used_tokens": 50, "window_tokens": 100}}},
            })
            self.plugin.handle_frame({
                "event": "core.session_updated",
                "params": {"session": {"id": "s-usage", "status": "idle", "model": "m1",
                                       "usage": {"context": {"used_tokens": 50, "window_tokens": 100}}}},
            })
            changed.assert_not_called()
        self.assertIn(42, self.plugin.patch_ids)
        self.assertFalse(self.plugin.needs_render)
        self.assertNotIn("main_view", self.plugin.dirty_slots)
        self.assertIn("right_panel", self.plugin.dirty_slots)
        self.plugin.patch_ids.discard(42)

        # 仅非上下文字段变化的 core.usage_updated 不应标脏任何槽位。
        self.plugin.dirty_slots.clear()
        self.plugin.handle_frame({
            "event": "core.usage_updated",
            "params": {"session_id": "s-usage", "usage": {
                "context": {"used_tokens": 50, "window_tokens": 100},
                "session_total": {"total_tokens": 999},
            }},
        })
        self.assertEqual(self.plugin.dirty_slots, set())

        # 状态真实变化时仍须触发 group_changed。
        with patch.object(self.plugin, "group_changed", wraps=self.plugin.group_changed) as changed:
            self.plugin.handle_frame({
                "event": "core.session_updated",
                "params": {"session": {"id": "s-usage", "status": "running", "model": "m1"}},
            })
            changed.assert_called_once_with(group_id)

    def test_reopening_pinned_stream_renders_each_delta_once_with_or_without_selected_member(self):
        store = self.plugin.store
        for focus_member in (False, True):
            with self.subTest(focus_member=focus_member):
                group_id = store.create_group(f"研发 {focus_member}", "ws")["id"]
                member = store.add_member(group_id, "开发", "runner")
                reply = store.append_message(group_id, "member", "开发", "已落盘：",
                                             sender_id=member["id"], status="streaming")
                self.plugin.select_group(group_id)
                main = self.render()["main_view"]
                if focus_member:
                    chip = find_ui(self.open_roster(), key=f"select-member-{member['id']}")
                    self.click(chip, "select_member", slot="popover")
                    self.assertNotIn("main_view", self.render())
                card_key = f"msg-{reply['id']}"
                self.assertEqual(find_ui(find_ui(main, key=card_key), key="body")["text"], "已落盘：")
                self.slot_visible("main_view", False)
                for index in range(12):
                    store.append_message(group_id, "user", "你", f"补充 {index}", mentions=["开发"])
                for text in ("内存", "增量"):
                    store.append_message_delta(reply["id"], text)

                self.slot_visible("main_view", True)
                main = self.render()["main_view"]
                cards = list(walk_ui(find_ui(main, key="chat_scroll")))
                keys = [card.get("key") for card in cards]
                self.assertEqual(keys.count(card_key), 1)
                self.assertLess(keys.index("pinned-streaming-banner"), keys.index(card_key))
                self.assertEqual(find_ui(find_ui(main, key=card_key), key="body")["text"], "已落盘：内存增量")

    def test_timed_stream_flush_retries_when_another_connection_holds_a_write_lock(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        reply = store.append_message(group_id, "member", "开发", "已有", status="streaming")
        msg_id = reply["id"]
        store.append_message_delta(msg_id, "第一段")
        self.plugin.orchestrator.next_stream_flush_at = self.now
        store.connection.execute("PRAGMA busy_timeout = 0")

        with closing(sqlite3.connect(Path(self.directory.name) / "groups.db")) as writer:
            writer.execute("BEGIN IMMEDIATE")
            self.plugin.poll_watchdog()
            self.assertAlmostEqual(self.plugin.wait_seconds(), 0.5)
            self.assertEqual(store.get_message(msg_id)["content"], "已有第一段")
            store.append_message_delta(msg_id, "第二段")
            writer.rollback()

            self.plugin.poll_watchdog()
            self.assertEqual(writer.execute("SELECT content FROM group_messages WHERE id = ?", (msg_id,)).fetchone(),
                             ("已有",))
            self.now += 0.5
            self.plugin.poll_watchdog()
            self.assertEqual(writer.execute("SELECT content FROM group_messages WHERE id = ?", (msg_id,)).fetchone(),
                             ("已有第一段第二段",))
            self.assertEqual(store.get_message(msg_id)["content"], "已有第一段第二段")
            self.assertIsNone(self.plugin.wait_seconds())

    def bot_request(self, tool, **arguments):
        self.plugin.handle_frame({"id": "bot-call", "method": "mcp.call_tool", "params": {
            "tool_name": tool, "arguments": arguments, "caller": "runner", "caller_target": "bots",
        }})
        return self.frames()

    def test_mcp_targets_annotations_and_trusted_caller(self):
        private = {
            "list_pending_controls", "list_pending_decisions", "respond_approval", "answer_question",
            "resolve_user_decision", "create_group", "update_group",
            "add_member", "remove_member", "rename_topic", "mark_topic_read",
        }
        runner_only = {"request_user_decision"}
        readonly = {
            "list_groups", "list_runners", "get_group", "list_topics", "read_group_messages",
            "search_group_messages", "list_pending_controls", "list_pending_decisions",
        }
        idempotent = readonly | {"mark_topic_read", "request_user_decision", "resolve_user_decision"}
        external = {"post_group_message", "respond_approval"}
        destructive = external | {"update_member", "update_group", "remove_member", "archive_topic",
                                  "stop_member", "stop_group_relay", "reset_member"}
        for tool in mcp.TOOLS:
            name = tool["name"]
            expected_targets = ["bots"] if name in private else (["runners"] if name in runner_only else None)
            self.assertEqual(tool.get("targets"), expected_targets)
            self.assertEqual(tool["annotations"], dict(
                read_only_hint=name in readonly, destructive_hint=name in destructive,
                open_world_hint=name in external, idempotent_hint=name in idempotent,
            ))
            if name in private:
                with self.assertRaisesRegex(ValueError, "Bot"):
                    mcp.call_tool(self.plugin, {"caller": "bot", "caller_target": "runners",
                                                "tool_name": name, "arguments": {}})
            if name in runner_only:
                with self.assertRaisesRegex(ValueError, "执行器"):
                    mcp.call_tool(self.plugin, {"caller": "bot", "caller_target": "bots",
                                                "tool_name": name, "arguments": {}})
        group_id = self.plugin.store.create_group("权限", "ws")["id"]
        member = self.plugin.store.add_member(group_id, "成员", "runner")
        args = dict(group_id=group_id, member_id=member["id"], permission_mode="full_access")
        with self.assertRaisesRegex(ValueError, "permission_mode"):
            mcp.call_tool(self.plugin, {"caller": "bot", "caller_target": "runners",
                                        "tool_name": "update_member", "arguments": args})
        frames = self.bot_request("update_member", **args)
        self.assertTrue(frames[-1]["ok"])
        self.assertEqual(self.plugin.store.get_member(member["id"])["permission_mode"], "full_access")

    def test_mcp_monitor_stream_completion_counts_filters_and_read(self):
        store, relay = self.plugin.store, self.plugin.orchestrator
        group = store.create_group("巡检", "ws")
        gid, first = group["id"], group["topic_id"]
        member = store.add_member(gid, "实施", "runner", max_concurrency=2)
        mid = member["id"]
        for slot in (1, 2):
            instance = store.get_or_create_instance(mid, slot)
            store.update_instance(instance["id"], session_id=f"s{slot}")
        second = store.create_topic(gid)["id"]
        instance = store.get_or_create_instance(mid, 2)
        store.update_instance(instance["id"], session_id="s3")
        relay.approvals["s1"] = {"approval_id": "a"}
        relay.questions["s1"] = {"question_id": "q"}
        turn = Turn(mid, gid, "s2", first, started=True, instance_slot=2, stalled_warned=True)
        relay.turns[turn.key] = turn
        self.plugin.sessions["s3"] = {"status": "running"}
        relay.host_queues["s2"] = [{"id": "pending"}]
        queued = Turn(mid, gid, "s2", first, instance_slot=2, request_id="pending", queued=True)
        relay.follow_ups[queued.sender] = queued
        old = store.append_message(gid, "member", "实施", topic_id=first, status="streaming")
        new = store.append_message(gid, "user", "我", "后发先完成")
        archived = store.create_topic(gid)["id"]
        store.append_message(gid, "user", "我", "已归档")
        store.archive_topic(gid, archived)
        store.add_topic_unread(first)
        report, _ = self.mcp_call("list_groups", only_unread=True, only_active=True, only_attention=True)
        row, = report["groups"]
        self.assertEqual([row[k] for k in ("active_topic_count", "running_count", "queued_count",
                                           "waiting_count", "stalled_count", "has_attention")], [2, 2, 1, 2, 1, True])
        self.assertEqual(row["latest_message_id"], new["id"])
        self.assertNotIn("lead_activity_at_ms", row)
        cursor = row["last_activity_at_ms"]
        store.bump_group_lead_activity(gid)
        self.assertEqual(self.mcp_call("list_groups", updated_after_ms=cursor)[0]["groups"], [])
        store.append_message_delta(old["id"], "先发后完成")
        store.flush_message_deltas()
        flushed, = self.mcp_call("list_groups", updated_after_ms=cursor)[0]["groups"]
        store.update_message(old["id"], status="completed")
        final, = self.mcp_call("list_groups", updated_after_ms=flushed["last_activity_at_ms"])[0]["groups"]
        self.assertEqual(final["latest_message_id"], new["id"])
        topics = self.mcp_call("list_topics", group_id=gid)[0]["topics"]
        self.assertEqual((topics[0]["last_message_sender"], topics[0]["last_message_preview"],
                          topics[0]["latest_message_id"], topics[0]["waiting_count"]), ("实施", "先发后完成", old["id"], 2))
        self.assertEqual(topics[1]["running_count"], 1)
        self.mcp_call("read_group_messages", group_id=gid, topic_id=first)
        self.assertEqual(store.get_topic(first)["unread_count"], 1)
        self.assertFalse(self.bot_request("mark_topic_read", group_id=gid)[0]["ok"])
        self.mcp_call("mark_topic_read", group_id=gid, topic_id=first)
        self.assertEqual(self.mcp_call("list_groups", only_unread=True)[0]["groups"], [])
        relay.questions.clear()
        relay.approvals.clear()
        self.assertTrue(self.mcp_call("list_groups", only_attention=True)[0]["groups"])
        turn.stalled_warned = False
        self.assertFalse(self.mcp_call("list_groups", only_attention=True)[0]["groups"])

    @patch("store.now_ms", return_value=1000)
    def test_mcp_topic_changes_advance_group_cursor_in_same_millisecond(self, clock):
        store = self.plugin.store
        gid = store.create_group("巡检", "ws")["id"]
        cursor = self.mcp_call("list_groups")[0]["groups"][0]["last_activity_at_ms"]

        def changed(active):
            nonlocal cursor
            row, = self.mcp_call("list_groups", updated_after_ms=cursor)[0]["groups"]
            self.assertEqual((row["id"], row["active_topic_count"]), (gid, active))
            self.assertGreater(row["updated_at_ms"], cursor)
            self.assertGreater(row["last_activity_at_ms"], cursor)
            cursor = row["last_activity_at_ms"]

        clock.return_value = 2000
        tid = self.mcp_call("create_topic", group_id=gid)[0]["topic_id"]
        changed(2)
        deleted, _ = self.mcp_call("archive_topic", group_id=gid, topic_id=tid)
        self.assertEqual(deleted["topic"]["status"], "deleted")
        changed(1)
        tid = self.mcp_call("create_topic", group_id=gid)[0]["topic_id"]
        store.append_message(gid, "user", "我", "保留话题", topic_id=tid)
        changed(2)
        self.mcp_call("rename_topic", group_id=gid, topic_id=tid, title="新标题")
        changed(2)
        # 模拟升级前已存在的群记录，最新时间只在即将归档的话题上。
        with store.connection:
            store.connection.execute("UPDATE group_topics SET updated_at_ms = 3000 WHERE id = ?", (tid,))
        cursor = self.mcp_call("list_groups")[0]["groups"][0]["last_activity_at_ms"]
        self.assertEqual(cursor, 3000)
        archived, _ = self.mcp_call("archive_topic", group_id=gid, topic_id=tid)
        self.assertEqual(archived["topic"]["status"], "archived")
        changed(1)
        self.mcp_call("reopen_topic", group_id=gid, topic_id=tid)
        changed(2)

    def test_mcp_controls_cross_check_session_member_slot_and_topic_before_rpc(self):
        store, relay = self.plugin.store, self.plugin.orchestrator
        group = store.create_group("控制卡", "ws")
        gid, tid = group["id"], group["topic_id"]
        member = store.add_member(gid, "甲", "runner", max_concurrency=2)
        other = store.add_member(gid, "乙", "runner")
        store.update_member(other["id"], session_id="other")
        for slot in (1, 2):
            instance = store.get_or_create_instance(member["id"], slot)
            store.update_instance(instance["id"], session_id=f"s{slot}")
        other_topic = store.create_topic(gid)["id"]
        relay.approvals["s2"] = {"approval_id": "a", "options": [{"id": "allow"}]}
        relay.questions["s2"] = {"question_id": "q", "questions": [{"id": "input"}]}
        for tool, payload in (
            ("respond_approval", {"approval_id": "a", "option_id": "allow"}),
            ("answer_question", {"question_id": "q", "answers": [{"id": "input", "custom_text": "回答"}]}),
        ):
            args = dict(group_id=gid, topic_id=tid, session_id="s2", member_name="甲-2", **payload)
            for conflict in ({"member_name": "乙"}, {"member_name": "甲-1"}, {"topic_id": other_topic}):
                with self.subTest(tool=tool, conflict=conflict):
                    error, = self.bot_request(tool, **{**args, **conflict})
                    self.assertEqual(error["id"], "bot-call")
                    self.assertFalse(error["ok"])
                    self.assertEqual(error["error"]["code"], "invalid_params")
            request, = self.bot_request(tool, **args)
            self.assertEqual(request["method"], f"core.{tool}")
            self.assertEqual(request["params"], dict(session_id="s2", **payload))
            self.reply(request, {"ok": True})
            self.assertTrue(self.frames()[-1]["ok"])

    def test_mcp_control_scope_exact_match_approval_and_async_failure(self):
        store, relay = self.plugin.store, self.plugin.orchestrator
        group = store.create_group("甲", "ws")
        gid, topic = group["id"], group["topic_id"]
        member = store.add_member(gid, "成员", "runner", max_concurrency=2)
        for slot in (1, 2):
            instance = store.get_or_create_instance(member["id"], slot)
            store.update_instance(instance["id"], session_id=f"s{slot}")
        other = store.create_group("乙", "ws")["id"]
        other_topic = store.create_topic(gid)["id"]
        relay.approvals["s2"] = {"approval_id": "a", "title": "写文件", "detail": "private-path",
                                 "options": [{"id": "allow", "label": "允许"}]}
        card, = self.mcp_call("list_pending_controls")[0]["controls"]
        self.assertEqual((card["control_type"], card["control_id"], card["instance_slot"], card["detail"],
                          card["topic_id"], card["member_id"]), ("approval", "a", 2, "private-path", topic, member["id"]))
        self.assertEqual(self.mcp_call("list_pending_controls", group_id=other)[0]["controls"], [])
        self.assertNotIn("private-path", str(self.mcp_call("get_group", group_id=gid, topic_id=topic)))
        args = dict(group_id=gid, approval_id="a", session_id="s2", option_id="allow")
        for change in (dict(group_id=other), dict(topic_id=other_topic), dict(session_id="s1"),
                       dict(approval_id="old"), dict(option_id="bogus")):
            self.assertFalse(self.bot_request("respond_approval", **{**args, **change})[0]["ok"])
        by_name = dict(group_id=gid, approval_id="a", member_name="成员", option_id=None)
        self.assertFalse(self.bot_request("respond_approval", **by_name)[0]["ok"])
        self.assertFalse(self.bot_request("respond_approval", **by_name, topic_id=topic)[0]["ok"])
        self.assertFalse(self.bot_request("respond_approval", group_id=gid, session_id="s2", approval_id="a")[0]["ok"])
        request, = self.bot_request("respond_approval", **args)
        self.assertEqual(request["method"], "core.respond_approval")
        self.assertFalse(self.bot_request("respond_approval", **args)[0]["ok"])
        self.plugin.handle_frame({"id": request["id"], "ok": False, "error": {"message": "host failure"}})
        self.assertFalse(self.frames()[0]["ok"])
        by_name.update(member_name="成员-2", topic_id=topic)
        request, = self.bot_request("respond_approval", **by_name)
        self.assertIsNone(request["params"]["option_id"])
        self.reply(request, {"ok": True})
        self.assertTrue(self.frames()[-1]["ok"])
        self.assertFalse(self.bot_request("respond_approval", **args)[0]["ok"])

    def test_mcp_question_validation_and_secret_redaction(self):
        store, relay = self.plugin.store, self.plugin.orchestrator
        gid = store.create_group("提问", "ws")["id"]
        member = store.add_member(gid, "问答", "runner")
        store.update_member(member["id"], session_id="sid")
        relay.questions["sid"] = {"question_id": "q", "questions": [
            {"id": "one", "options": [{"value": "a"}, {"value": "b"}]},
            {"id": "two", "secret": True, "options": [{"value": "x"}], "allow_custom": True},
        ]}
        args = dict(group_id=gid, session_id="sid", question_id="q")
        secret = {"id": "two", "custom_text": "secret-answer"}
        choice = {"id": "one", "selected": ["a"]}
        for answers in ([], [choice], [choice, choice], [{"id": "stale"}, secret],
                        [dict(choice, selected=["bad"]), secret], [dict(choice, selected=["a", "b"]), secret],
                        [{"id": "one", "custom_text": "hidden"}, secret]):
            error, = self.bot_request("answer_question", **args, answers=answers)
            self.assertFalse(error["ok"])
            self.assertNotIn("secret-answer", str(error))
        self.assertFalse(self.bot_request("answer_question", **args)[0]["ok"])
        self.assertFalse(self.bot_request("answer_question", **dict(args, question_id="old"), answers=None)[0]["ok"])
        for success in (False, True):
            request, = self.bot_request("answer_question", **args, answers=[choice, secret])
            self.assertEqual(request["params"]["answers"], [choice, secret])
            self.assertFalse(self.bot_request("answer_question", **args, answers=None)[0]["ok"])
            self.plugin.handle_frame({"id": request["id"], "ok": success, "error": {"message": "secret-answer"}})
            frames = self.frames()
            self.assertEqual(frames[-1]["ok"], success)
            self.assertNotIn("secret-answer", str(frames))
            self.assertNotIn("secret-answer", str(store.list_messages(gid)))
        self.assertEqual(frames[-1]["result"]["structured_content"]["answered_count"], 2)
        relay.questions["sid"] = {"question_id": "multi", "questions": [{
            "id": "multi", "options": [{"value": "a"}, {"value": "b"}], "allow_other": True, "multi_select": True,
        }]}
        multi = {"id": "multi", "selected": ["a", "b"], "custom": "其他"}
        request, = self.bot_request("answer_question", **dict(args, question_id="multi"), answers=[multi])
        self.assertEqual(request["params"]["answers"][0]["custom_text"], "其他")
        self.reply(request, {"ok": True})
        self.frames()
        relay.questions["sid"] = {"question_id": "next", "questions": []}
        request, = self.bot_request("answer_question", **dict(args, question_id="next"), answers=None)
        self.reply(request, {"ok": True})
        self.assertTrue(self.frames()[-1]["result"]["structured_content"]["skipped"])

    def test_mcp_create_atomic_member_validation_and_group_updates(self):
        store = self.plugin.store
        lead = dict(display_name="Lead", runner_id="runner", is_lead=True, max_concurrency=2)
        worker = dict(display_name="实施", runner_id="runner")
        args = dict(name="研发", workspace_id="ws", description="测试")
        for patch_member in (dict(display_name="lead-1"), dict(runner_id="missing"), dict(model="bad"),
                             dict(thinking_level="bad"), dict(service_tier="bad"), dict(permission_mode="bad"),
                             dict(max_concurrency=6), dict(is_lead=True)):
            error, = self.bot_request("create_group", **args, members=[lead, {**worker, **patch_member}])
            self.assertFalse(error["ok"])
        self.assertFalse(self.bot_request("create_group", name="错误", workspace_id="bad")[0]["ok"])
        self.assertEqual(store.list_groups(), [])
        insert = store._insert_member

        def fail_second(gid, mid, fields):
            if fields["display_name"] == "实施":
                raise ValueError("写入中断")
            insert(gid, mid, fields)

        with patch.object(store, "_insert_member", side_effect=fail_second):
            self.assertFalse(self.bot_request("create_group", **args, members=[lead, worker])[0]["ok"])
        for table in ("groups", "group_topics", "group_members"):
            self.assertEqual(store.connection.execute(f"SELECT count(*) FROM {table}").fetchone()[0], 0)
        result, frames = self.mcp_call("create_group", **args, members=[lead])
        self.assertTrue(any(f.get("method") == "mcp.register_resources" for f in frames))
        gid, topic = result["group"]["id"], result["topic_id"]
        self.assertEqual(result["group"]["lead_member_id"], result["members"][0]["id"])
        self.assertFalse(self.bot_request("add_member", group_id=gid, **worker, model="bad")[0]["ok"])
        added = self.mcp_call("add_member", group_id=gid, **worker)[0]["member"]
        self.assertEqual((added["model"], added["thinking_level"]), ("model", "high"))
        store.update_member(added["id"], session_id="sid")
        self.mcp_call("update_group", group_id=gid, name="新群", description="新简介", lead_member_id=added["id"])
        self.assertTrue(store.get_member(added["id"])["is_lead"])
        self.assertFalse(store.get_member(result["members"][0]["id"])["is_lead"])
        _, frames = self.mcp_call("rename_topic", group_id=gid, topic_id=topic, title="新标题")
        tags = next(f["params"]["tags"] for f in frames if f.get("method") == "ui.set_session_tags")
        self.assertEqual(tags[0]["item"]["label"], "新群 · 新标题 · 实施")
        runs = []
        for tid in (topic, store.create_topic(gid)["id"]):
            msg = store.append_message(gid, "user", "我", "任务", topic_id=tid)
            runs.append(store.create_run(gid, msg["id"], "round_robin")["id"])
        self.assertFalse(self.bot_request("update_group", group_id=gid, archived=True, lead_member_id="bad")[0]["ok"])
        self.assertTrue(all(store.get_run(rid)["status"] == "active" for rid in runs))
        _, frames = self.mcp_call("update_group", group_id=gid, archived=True, lead_member_id=None)
        self.assertIsNone(store.get_group(gid)["lead_member_id"])
        self.assertTrue(all(store.get_run(rid)["status"] == "stopped" for rid in runs))
        self.assertEqual(store.list_groups(), [])
        resources = next(f["params"]["resources"] for f in frames if f.get("method") == "mcp.register_resources")
        self.assertEqual(len(resources), 1)

    def test_mcp_force_remove_waits_for_inflight_create_and_send(self):
        store, relay = self.plugin.store, self.plugin.orchestrator
        for phase in ("create", "send"):
            with self.subTest(phase=phase):
                gid = store.create_group(phase, "ws")["id"]
                member = store.add_member(gid, "开发", "runner", model="model", thinking_level="high")
                relay.post_message(gid, "@开发 检查")
                create, = [f for f in self.frames() if f.get("method") == "core.create_session"]
                self.assertTrue(create["params"]["managed"])
                args = dict(group_id=gid, member_id=member["id"], force=True)
                if phase == "create":
                    self.assertEqual(self.bot_request("remove_member", **args), [])
                self.reply(create, {"id": phase, "model": "model", "thinking_level": "high"})
                frames = self.frames()
                if phase == "send":
                    send, = [f for f in frames if f.get("method") == "core.send_prompt"]
                    self.assertEqual(self.bot_request("remove_member", **args), [])
                    self.reply(send, {"request_id": "started"})
                    cancel, = [f for f in self.frames() if f.get("method") == "core.cancel_request"]
                    self.assertEqual(cancel["params"], {"request_id": "started"})
                    self.assertIsNotNone(store.get_member(member["id"]))
                    self.reply(cancel, {"cancelled": True})
                    frames = self.frames()
                self.assertFalse(any(f.get("method") == "core.send_prompt" for f in frames))
                self.assertTrue(next(f for f in frames if f.get("id") == "bot-call")["ok"])
                self.assertIsNone(store.get_member(member["id"]))
                self.assertFalse(relay.turns)

    def test_mcp_remove_all_topics_strict_idle_and_force_ack(self):
        store, relay = self.plugin.store, self.plugin.orchestrator
        gid = store.create_group("移除", "ws")["id"]
        mid = store.add_member(gid, "成员", "runner", max_concurrency=2)["id"]
        first = store.get_or_create_instance(mid, 2)
        store.update_instance(first["id"], session_id="busy")
        store.create_topic(gid)
        second = store.get_or_create_instance(mid, 1)
        store.update_instance(second["id"], session_id="queued")
        args = dict(group_id=gid, member_name="成员")
        for mapping, value in ((relay.questions, {"question_id": "q"}), (relay.approvals, {"approval_id": "a"}),
                               (relay.host_queues, [{"id": "queued"}]), (self.plugin.sessions, {"status": "running"})):
            mapping["busy"] = value
            self.assertFalse(self.bot_request("remove_member", **args)[0]["ok"])
            mapping.pop("busy")
        msg = store.append_message(gid, "user", "我", "待分派")
        run = store.create_run(gid, msg["id"], "round_robin", [{"member_id": mid, "msg_id": msg["id"]}])
        self.assertFalse(self.bot_request("remove_member", **args)[0]["ok"])
        self.plugin.sessions["busy"] = {"status": "running"}
        relay.host_queues["queued"] = [{"id": "item"}]
        for success in (False, True):
            frames = self.bot_request("remove_member", **args, force=True)
            requests = {f["method"]: f for f in frames}
            self.assertEqual(set(requests), {"core.cancel_session", "core.remove_queued"})
            self.reply(requests["core.remove_queued"], {"removed": True})
            self.assertEqual(self.frames(), [])
            self.assertIsNotNone(store.get_member(mid))
            self.reply(requests["core.cancel_session"], {"cancelled": success})
            self.assertEqual(self.frames()[-1]["ok"], success)
            if not success:
                self.assertEqual(store.member_for_session("busy")["id"], mid)
                self.assertEqual(store.get_run(run["id"])["pending_queue"], run["pending_queue"])
        self.assertIsNone(store.get_member(mid))
        self.assertFalse(store.get_run(run["id"])["pending_queue"])
        idle = store.add_member(gid, "空闲", "runner")
        self.assertTrue(self.mcp_call("remove_member", group_id=gid, member_id=idle["id"])[0]["removed"])

    def test_mcp_lists_available_runners_and_normalizes_model_options(self):
        runner = self.plugin.runners["runner"]
        runner.update(default_model="model", detected_models=["model", "mini"], binary_path="/private",
                      model_thinking_levels={"model": ["high", "low"], "mini": []},
                      model_default_service_tiers={"model": "priority"}, model_service_tiers={"mini": []})
        self.plugin.runners["offline"] = {"id": "offline", "display_name": "离线", "available": False}
        catalog, _ = self.mcp_call("list_runners")
        item, = catalog["runners"]
        self.assertNotIn("binary_path", item)
        self.assertEqual(item["model_thinking_levels"], runner["model_thinking_levels"])
        self.assertEqual(item["models"], [
            {"id": "model", "is_default": True, "thinking_levels": ["low", "high"],
             "default_thinking_level": "high", "service_tiers": SPEED_TIERS, "default_service_tier": "priority"},
            {"id": "mini", "is_default": False, "thinking_levels": [],
             "default_thinking_level": None, "service_tiers": [], "default_service_tier": None},
        ])
        all_runners, _ = self.mcp_call("list_runners", include_unavailable=True)
        self.assertEqual([item["id"] for item in all_runners["runners"]], ["runner", "offline"])
        self.assertEqual(all_runners["runners"][1]["models"], [])

    def test_mcp_clear_is_topic_scoped_and_reports_zero_and_max_context(self):
        store = self.plugin.store
        group = store.create_group("研发", "ws")
        gid, tid = group["id"], group["topic_id"]
        lead = store.add_member(gid, "规划", "runner", is_lead=True)
        store.update_member(lead["id"], session_id="lead")
        mid = store.add_member(gid, "开发", "runner", max_concurrency=2)["id"]
        for slot in (1, 2):
            instance = store.get_or_create_instance(mid, slot)
            store.update_instance(instance["id"], session_id=f"dev{slot}")
        usages = self.plugin.orchestrator.usages
        for used in (None, 0, 72):
            if used is not None:
                usages["dev2"] = {"context": {"used_tokens": used, "window_tokens": 100}}
            state, _ = self.mcp_call("get_group", group_id=gid)
            self.assertIsNone(state["members"][0]["context_percent"])
            dev = state["members"][1]
            self.assertEqual(dev["context_percent"], used)
            self.assertEqual(dev["instances"][1]["context_percent"], used)
            if used == 0:
                usages["dev1"] = usages["dev2"]
        other = store.create_topic(gid)["id"]
        instance = store.get_or_create_instance(mid, 2, topic_id=other)
        store.update_instance(instance["id"], session_id="other")
        foreign = store.create_group("其他", "ws")["id"]
        foreign_lead = store.add_member(foreign, "组长", "runner", is_lead=True)
        store.update_member(foreign_lead["id"], session_id="foreign")
        args = dict(group_id=gid, member_name="开发-2")
        for caller, topic in (("dev1", tid), ("unbound", tid), ("bot", tid), ("foreign", tid), ("lead", other)):
            with self.subTest(caller=caller), self.assertRaisesRegex(ValueError, "Lead"):
                mcp.call_tool(self.plugin, dict(tool_name="reset_member", caller=caller, caller_target="runners",
                                                arguments=dict(args, topic_id=topic)))
        with self.assertRaisesRegex(ValueError, "topic_id"):
            mcp.call_tool(self.plugin, dict(tool_name="reset_member", caller="bot", caller_target="bots", arguments=args))
        result, _ = self.mcp_call("reset_member", caller="lead", **args, reason="切换任务")
        self.assertEqual(result["reset_targets"], ["开发-2"])
        self.assertIsNotNone(store.member_for_session("dev1"))
        self.assertIsNone(store.member_for_session("dev2"))
        self.assertIsNotNone(store.member_for_session("other"))
        history, _ = self.mcp_call("read_group_messages", group_id=gid, topic_id=tid)
        notice = history["messages"][-1]
        self.assertEqual(notice["sender_name"], "上下文重置")
        self.assertIn("规划", notice["content"])
        result = mcp.call_tool(self.plugin, dict(tool_name="reset_member", caller="bot", caller_target="bots",
                                                arguments=dict(args, topic_id=other)))
        self.assertTrue(result["structured_content"]["reset"])
        self.assertIsNone(store.member_for_session("other"))

    def test_mcp_member_update_requires_lead_only_when_bindings_would_be_lost(self):
        store = self.plugin.store
        gid = store.create_group("研发", "ws")["id"]
        lead = store.add_member(gid, "规划", "runner", is_lead=True)
        store.update_member(lead["id"], session_id="lead")
        mid = store.add_member(gid, "开发", "runner", max_concurrency=3, thinking_level="high")["id"]
        for slot in (1, 2):
            instance = store.get_or_create_instance(mid, slot)
            store.update_instance(instance["id"], session_id=f"dev{slot}")
        store.create_topic(gid)
        args = dict(group_id=gid, member_id=mid)
        for caller in ("lead", "dev1", "unbound"):
            for change in ({"is_lead": True}, {"model": "model"}, {"runner_id": "alt"}, {"max_concurrency": 1}):
                if caller == "lead" and "is_lead" not in change:
                    continue
                with self.subTest(caller=caller, change=change), self.assertRaisesRegex(ValueError, "Bot"):
                    mcp.call_tool(self.plugin, dict(tool_name="update_member", caller=caller, caller_target="runners",
                                                    arguments=dict(args, **change)))
        self.mcp_call("update_member", caller="unbound", **args, max_concurrency=2, role_prompt="审核")
        self.assertIsNotNone(store.member_for_session("dev2"))
        self.mcp_call("update_member", caller="lead", **args, max_concurrency=1)
        self.assertIsNone(store.member_for_session("dev2"))
        self.assertIsNotNone(store.member_for_session("dev1"))
        self.mcp_call("update_member", caller="lead", **args, model="model")
        self.assertIsNone(store.member_for_session("dev1"))

    def test_mcp_member_patch_adapts_options_and_resets_bound_topics_in_another_group(self):
        store = self.plugin.store
        other = store.create_group("前台", "ws")["id"]
        self.plugin.select_group(other)
        local = store.add_member(other, "Dev", "runner")
        self.plugin.open_member_form(local)
        self.plugin.runners["runner"].update(detected_models=["model", "mini"],
                                             model_thinking_levels={"mini": ["low", "medium"]},
                                             model_service_tiers={"mini": []})
        self.plugin.runners["alt"] = {"id": "alt", "available": True, "default_model": "retired",
                                      "detected_models": ["basic", "other"]}
        group_id = store.create_group("后台", "ws")["id"]
        member = store.add_member(group_id, "Dev", "runner", model="model", thinking_level="high",
                                  service_tier="priority")
        store.update_member(member["id"], session_id="first")
        store.create_topic(group_id)
        store.update_member(member["id"], session_id="second")
        result, _ = self.mcp_call("update_member", caller="bot", group_id=group_id, member_name="dEV",
                                  model="mini", is_lead=True, max_concurrency=3, role_prompt="负责开发")
        self.assertTrue(result["sessions_reset"])
        self.assertEqual(result["changed_fields"], [
            "is_lead", "max_concurrency", "model", "role_prompt", "service_tier", "thinking_level",
        ])
        self.assertEqual(result["member"]["thinking_level"], "medium")
        self.assertIsNone(result["member"]["service_tier"])
        self.assertEqual(store.get_group(group_id)["lead_member_id"], member["id"])
        for sid in ("first", "second"):
            self.assertIsNone(store.member_for_session(sid))
        self.assertEqual(self.plugin.panel_member_form, {**local, "avatar_seed_custom": False})
        self.assertEqual(store.get_member(local["id"]), local)
        instance = store.get_or_create_instance(member["id"], 2)
        store.update_instance(instance["id"], session_id="slot")
        args = {"group_id": group_id, "member_id": member["id"]}
        switched, _ = self.mcp_call("update_member", **args, runner_id="alt")
        self.assertTrue(switched["sessions_reset"])
        self.assertIsNone(store.member_for_session("slot"))
        self.assertEqual(switched["member"]["model"], "basic")
        self.assertIsNone(switched["member"]["thinking_level"])
        self.assertEqual(switched["member"]["role_prompt"], "负责开发")
        self.plugin.runners["alt"]["default_model"] = "other"
        default, _ = self.mcp_call("update_member", **args, model=None)
        self.assertIsNone(default["member"]["model"])
        self.assertFalse(default["sessions_reset"])
        unchanged, _ = self.mcp_call("update_member", **args, member_name="DEV", model=None)
        self.assertEqual(unchanged["changed_fields"], [])

    def test_mcp_member_options_sync_existing_sessions_and_invalidate_open_form(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        self.plugin.runners["runner"]["thinking_levels"] = ["low", "high", "xhigh"]
        member = store.add_member(group_id, "开发", "runner", model="model", thinking_level="xhigh")
        for sid in ("first", "second"):
            if sid == "second":
                store.create_topic(group_id)
            bound = store.update_member(member["id"], session_id=sid)
            store.update_execution(bound, delegated_thinking_level="high")
            self.plugin.sessions[sid] = {"id": sid, "runner_id": "runner", "status": "idle", "model": "model",
                                         "thinking_level": "high"}
        self.plugin.select_group(group_id)
        self.plugin.open_member_form(member)
        revision = self.plugin.panel_revision
        self.plugin.dirty_slots.clear()
        options = {"thinking_level": "low", "service_tier": "priority", "permission_mode": "read_only"}
        result, frames = self.mcp_call("update_member", group_id=group_id, member_id=member["id"], **options)
        self.assertFalse(result["sessions_reset"])
        self.assertEqual(result["changed_fields"], sorted(options))
        self.assertCountEqual([frame["params"] for frame in frames if frame.get("method") == "core.update_session"],
                              [dict(options, session_id=sid) for sid in ("first", "second")])
        for sid in ("first", "second"):
            self.assertIsNone(store.member_for_session(sid)["delegated_thinking_level"])
        self.assertIsNone(self.plugin.panel_member_form)
        self.assertEqual(self.plugin.panel_revision, revision + 1)
        self.assertTrue({"popover", "right_panel", "main_view"} <= self.plugin.dirty_slots)

    def test_mcp_member_patch_rejects_invalid_selection_and_identifiers(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        member = store.add_member(group_id, "Dev", "runner", model="retired", thinking_level="high",
                                  max_concurrency=2)
        store.add_member(group_id, "QA", "runner")
        args = {"group_id": group_id, "member_id": member["id"]}
        result, _ = self.mcp_call("update_member", **args, role_prompt="开发", display_name="Code")
        self.assertEqual(result["changed_fields"], ["display_name", "role_prompt"])
        for error, message, arguments in [
            (KeyError, "未找到群聊", dict(args, group_id="missing", is_lead=True)),
            (ValueError, "member_id", {"group_id": group_id, "role_prompt": "缺少成员"}),
            (ValueError, "同一成员", dict(args, member_name="QA", is_lead=True)),
            (ValueError, "至少指定", args),
            (KeyError, "未找到该成员", {"group_id": group_id, "member_name": "Code-1", "is_lead": True}),
            (KeyError, "未找到该成员", dict(args, member_id="missing", is_lead=True)),
            (ValueError, "执行器", dict(args, runner_id="missing")),
            (ValueError, "模型不可用", dict(args, model="retired")),
            (ValueError, "模型不可用", dict(args, model="missing")),
            (ValueError, "思考档位", dict(args, model="model", thinking_level="ultra")),
            (ValueError, "最大思考", dict(args, model="model", thinking_level=None)),
            (ValueError, "速度档位", dict(args, model="model", service_tier="missing")),
        ]:
            with self.subTest(arguments=arguments), self.assertRaisesRegex(error, message):
                mcp.call_tool(self.plugin, {"tool_name": "update_member", "arguments": arguments})
        stored = store.get_member(member["id"])
        stored.pop("avatar")
        self.assertEqual(stored, result["member"])
        store.update_group(group_id, archived=True)
        with self.assertRaisesRegex(ValueError, "已归档群聊不能修改成员配置"):
            mcp.call_tool(self.plugin, {"tool_name": "update_member", "arguments": dict(args, is_lead=True)})

    def test_mcp_rejects_busy_self_and_replacement_of_busy_lead_in_another_topic(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        lead = store.add_member(group_id, "规划", "runner", is_lead=True, thinking_level="high")
        dev = store.add_member(group_id, "开发", "runner", thinking_level="high")
        store.update_member(lead["id"], session_id="busy")
        store.create_topic(group_id)
        relay = self.plugin.orchestrator
        for pending in (self.plugin.sessions, relay.host_queues, relay.approvals, relay.questions):
            pending["busy"] = [{"id": "q"}] if pending is relay.host_queues else {"status": "running"}
            for change in ({"member_name": "规划", "role_prompt": "新角色"}, {"member_id": dev["id"], "is_lead": True}):
                with self.subTest(change=change), self.assertRaisesRegex(ValueError, "正在运行或等待处理"):
                    mcp.call_tool(self.plugin, {"tool_name": "update_member", "caller": "bot" if "is_lead" in change else "busy",
                                                "arguments": dict(change, group_id=group_id)})
            del pending["busy"]
        self.assertEqual(store.get_group(group_id)["lead_member_id"], lead["id"])
        self.assertEqual(store.get_member(lead["id"])["role_prompt"], "")

    def test_mcp_replacing_lead_invalidates_previous_lead_form(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        old = store.add_member(group_id, "A", "runner", is_lead=True, thinking_level="high")
        new = store.add_member(group_id, "B", "runner", thinking_level="high")
        self.plugin.select_group(group_id)
        self.plugin.open_member_form(old)
        revision = self.plugin.panel_revision
        result, _ = self.mcp_call("update_member", group_id=group_id, member_id=new["id"], is_lead=True)
        self.assertEqual(result["changed_fields"], ["is_lead"])
        self.assertIsNone(self.plugin.panel_member_form)
        self.assertEqual(self.plugin.panel_revision, revision + 1)
        self.action("save_member", slot="command_tab", group_id=group_id,
                    inputs={"mf_display_name": "A", "mf_role_prompt": "过期输入"})
        self.assertEqual(store.get_group(group_id)["lead_member_id"], new["id"])
        self.assertFalse(store.get_member(old["id"])["is_lead"])

    def test_mcp_concurrency_change_requires_idle_retained_slots_across_topics(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        member = store.add_member(group_id, "开发", "runner", max_concurrency=2)
        slot = store.get_or_create_instance(member["id"], 1)
        store.update_instance(slot["id"], session_id="busy")
        store.create_topic(group_id)
        self.plugin.sessions["busy"] = {"status": "running"}
        with self.assertRaisesRegex(ValueError, "正在运行或等待处理"):
            mcp.call_tool(self.plugin, {"tool_name": "update_member", "arguments": {
                "group_id": group_id, "member_id": member["id"], "max_concurrency": 3,
            }})
        self.assertEqual(store.get_member(member["id"])["max_concurrency"], 2)

    def test_mcp_shrinking_concurrency_reports_only_removed_session_bindings(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        member = store.add_member(group_id, "开发", "runner", max_concurrency=3)
        for slot, sid in ((1, "kept"), (3, "removed")):
            instance = store.get_or_create_instance(member["id"], slot)
            store.update_instance(instance["id"], session_id=sid)
        store.create_topic(group_id)
        args = {"group_id": group_id, "member_id": member["id"]}
        result, _ = self.mcp_call("update_member", **args, max_concurrency=2)
        self.assertTrue(result["sessions_reset"])
        self.assertIsNone(store.member_for_session("removed"))
        store.get_or_create_instance(member["id"], 2)
        result, _ = self.mcp_call("update_member", **args, max_concurrency=1)
        self.assertFalse(result["sessions_reset"])
        self.assertEqual(store.member_for_session("kept")["id"], member["id"])

    def test_mcp_normalized_noop_preserves_unsaved_member_form(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        member = store.add_member(group_id, "B", "runner", thinking_level="high")
        self.plugin.select_group(group_id)
        self.plugin.open_member_form(member)
        form = self.plugin.panel_member_form
        form["permission_mode"] = "read_only"
        revision = self.plugin.panel_revision
        self.plugin.dirty_slots.clear()
        result, _ = self.mcp_call("update_member", group_id=group_id, member_name="B", display_name=" B ")
        self.assertEqual(result["changed_fields"], [])
        self.assertFalse(result["sessions_reset"])
        self.assertIs(self.plugin.panel_member_form, form)
        self.assertEqual(form["permission_mode"], "read_only")
        self.assertEqual(self.plugin.panel_revision, revision)
        self.assertNotIn("right_panel", self.plugin.dirty_slots)

    def test_mcp_pages_reads_and_matches_caller_before_routing(self):
        group_id = self.plugin.store.create_group("研发", "ws")["id"]
        self.plugin.store.add_member(group_id, "审查", "runner")
        runner_post, frames = self.mcp_call("post_group_message", caller="local-runner",
                                            group_id=group_id, content="@all 执行器消息")
        self.assertEqual(runner_post["message"]["mentions"], [])
        self.assertFalse(any(frame.get("method") == "core.create_session" for frame in frames))
        self.plugin.handle_frame({"id": "bot-post", "method": "mcp.call_tool", "params": {
            "tool_name": "post_group_message", "caller": "bot",
            "arguments": {"group_id": group_id, "content": "@all Bot 消息"},
        }})
        created, = self.frames()
        self.assertEqual(created["method"], "core.create_session")
        self.reply(created, {"id": "审查会话"})
        prepared = self.frames()
        self.assertFalse(any(frame.get("id") == "bot-post" for frame in prepared))
        sent = next(frame for frame in prepared if frame.get("method") == "core.send_prompt")
        self.reply(sent, {"request_id": "审查轮次"})
        routes, response = self.frames()
        self.assertEqual(routes["method"], "ui.set_session_notifications")
        self.assertEqual(response["id"], "bot-post")
        bot_post = response["result"]["structured_content"]
        self.assertEqual(bot_post["message"]["sender_name"], "Bot")
        self.assertEqual(bot_post["dispatches"][0]["delivery"], "started")
        page, _ = self.mcp_call("read_group_messages", group_id=group_id, limit=1.0)
        self.assertTrue(page["has_more"])
        self.assertEqual(page["first_id"], runner_post["message"]["id"])
        self.assertEqual(page["next_after_id"], runner_post["message"]["id"])
        next_page, _ = self.mcp_call("read_group_messages", group_id=group_id, limit=1,
                                     after_id=page["next_after_id"])
        self.assertEqual(next_page["messages"][0]["id"], bot_post["message"]["id"])

        # 按需拉取最新消息、往前翻页、按发送者过滤与多词搜索
        latest_page, _ = self.mcp_call("read_group_messages", group_id=group_id, latest=True, limit=1)
        self.assertEqual(len(latest_page["messages"]), 1)
        self.assertEqual(latest_page["messages"][0]["id"], bot_post["message"]["id"])
        self.assertTrue(latest_page["has_more"])
        earlier_page, _ = self.mcp_call(
            "read_group_messages", group_id=group_id, before_id=latest_page["first_id"], latest=True, limit=5,
        )
        self.assertEqual([msg["id"] for msg in earlier_page["messages"]], [runner_post["message"]["id"]])
        self.assertFalse(earlier_page["has_more"])
        by_sender, _ = self.mcp_call("read_group_messages", group_id=group_id, sender_name="Bot", latest=True, limit=5)
        self.assertEqual([msg["id"] for msg in by_sender["messages"]], [bot_post["message"]["id"]])
        found, _ = self.mcp_call("search_group_messages", group_id=group_id, query="Bot 消息")
        self.assertEqual(found["total_matches"], 1)
        self.assertFalse(found["truncated"])
        self.assertEqual([msg["id"] for msg in found["messages"]], [bot_post["message"]["id"]])
        filtered, _ = self.mcp_call("search_group_messages", group_id=group_id, query="消息", sender_name="执行器 · local-runner")
        self.assertEqual([msg["id"] for msg in filtered["messages"]], [runner_post["message"]["id"]])

        stopped, _ = self.mcp_call("stop_group_relay", group_id=group_id)
        self.assertEqual(stopped["stopped"], 1)

        self.plugin.handle_frame({"id": "resource", "method": "mcp.read_resource", "params": {
            "uri": f"agent-group://group/{group_id}/summary", "caller": "bot",
        }})
        contents = self.frames()[0]["result"]["contents"]
        self.assertEqual(json.loads(contents[0]["text"])["name"], "研发")

    def test_mcp_reports_live_slots_and_exact_host_dispatch_and_stops_one_slot(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        self.plugin.select_group(group_id)
        worker = store.add_member(group_id, "开发", "runner", max_concurrency=2)
        store.add_member(group_id, "验收", "runner")
        self.plugin.clock = lambda: now
        now = self.plugin.orchestrator._observed_at
        for slot in (1, 2):
            instance = store.get_or_create_instance(worker["id"], slot)
            sid = f"slot-{slot}"
            store.update_instance(instance["id"], session_id=sid)
            self.plugin.sessions[sid] = {"id": sid, "status": "idle", "thinking_level": "high"}
        state, _ = self.mcp_call("get_group", group_id=group_id)
        self.assertEqual([item["status"] for item in state["members"]], ["idle", "idle"])

        for slot in (1, 2):
            self.action("send", group_id=group_id, value=f"@开发-{slot} 开始")
            request, = self.frames()
            self.assertEqual(request["method"], "core.send_prompt")
            if slot == 1:
                self.assertNotIn("[当前运行状态]", request["params"]["prompt"])
            else:
                self.assertIn("[当前运行状态] 开发-1：运行中\n", request["params"]["prompt"])
                self.assertNotIn("编译内部命令", request["params"]["prompt"])
            self.reply(request, {"request_id": f"request-{slot}"})
            self.expect_notification_sync()
            self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
                "session_id": f"slot-{slot}", "request_id": f"request-{slot}",
                "kind": {"type": "tool_call", "tool_name": "编译内部命令", "ok": None},
            }}})
        now += 19

        def follow_up(slot, host_outcome, **args):
            self.plugin.handle_frame({"id": "follow-up", "method": "mcp.call_tool", "params": {
                "tool_name": "post_group_message", "caller": "bot",
                "arguments": {"group_id": group_id, "content": f"@开发-{slot} 追问", **args},
            }})
            request, = self.frames()
            self.assertEqual(request["method"], "core.submit_follow_up")
            self.assertEqual(request["params"]["mode"], args.get("delivery_mode", "queue"))
            self.assertEqual(request["params"]["session_id"], f"slot-{slot}")
            if "delivery_mode" in args:
                self.assertNotIn("thinking_level", request["params"])
            self.reply(request, host_outcome)
            response, = self.frames()
            self.assertEqual(response["id"], "follow-up")
            return response["result"]["structured_content"]["dispatches"][0]

        first = follow_up(1, {"outcome": "queued", "queued_id": "q-1"})
        second = follow_up(2, {"outcome": "queued", "queued_id": "q-2"})
        third = follow_up(1, {"outcome": "queued", "queued_id": "q-3"}, delivery_mode="steer")
        self.assertEqual((first["target"], first["delivery"], first["queued_count"]), ("开发-1", "queued", 1))
        self.assertEqual((third["delivery"], third["queued_count"]), ("queued", 2))
        self.plugin.handle_frame({"event": "core.approval_updated", "params": {
            "session_id": "slot-2", "approval": {"approval_id": "approve", "request_id": "request-2"},
        }})
        state, _ = self.mcp_call("get_group", group_id=group_id)
        live = state["members"][0]
        self.assertEqual((live["status"], live["queued_count"], live["running_seconds"]), ("waiting", 3, 19))
        self.assertEqual(
            [(item["status"], item["status_hint"], item["queued_count"]) for item in live["instances"]],
            [("running", "生成中", 2), ("waiting", "待审批", 1)],
        )

        self.action("cancel_queued", group_id=group_id, queued_id=first["queued_id"])
        removed, = self.frames()
        self.assertEqual((removed["method"], removed["params"]["queued_id"]), ("core.remove_queued", "q-1"))
        self.reply(removed, {"removed": True})
        stopped, frames = self.mcp_call("stop_member", group_id=group_id, member_name="开发-1")
        self.assertEqual(stopped, {"stopped": True, "target": "开发-1"})
        self.assertEqual([(frame["method"], frame["params"]) for frame in frames if "method" in frame], [
            ("core.remove_queued", {"session_id": "slot-1", "queued_id": "q-3"}),
            ("core.cancel_request", {"request_id": "request-1"}),
        ])
        remaining, = self.plugin.orchestrator.queued_for_member(group_id, worker["id"])
        self.assertEqual(remaining["queued_id"], second["queued_id"])
        state, _ = self.mcp_call("get_group", group_id=group_id)
        self.assertEqual(state["members"][0]["instances"][0]["status"], "idle")
        self.assertEqual(state["members"][0]["instances"][1]["status"], "waiting")

    def test_watchdog_polling_and_render_patch_share_monotonic_deadlines(self):
        current = 100.0
        self.plugin.clock = lambda: current
        self.plugin.poll_watchdog()
        self.assertIsNone(self.plugin.wait_seconds())
        turn = Turn("member", "group", "session", "topic", started=True)
        self.plugin.orchestrator.turns[turn.key] = turn
        self.plugin.poll_watchdog()
        self.plugin.next_patch_at = 101.0
        self.plugin.patch_ids = {99}
        self.assertAlmostEqual(self.plugin.wait_seconds(), 1.0)
        self.plugin.patch_ids.clear()
        self.assertAlmostEqual(self.plugin.wait_seconds(), 15.0)
        current = 115.0
        with patch.object(self.plugin.orchestrator, "check_watchdog") as check:
            self.plugin.poll_watchdog()
            self.plugin.poll_watchdog()
            check.assert_called_once()
        self.assertAlmostEqual(self.plugin.wait_seconds(), 15.0)
        self.plugin.orchestrator.turns.clear()
        self.plugin.poll_watchdog()
        self.assertIsNone(self.plugin.wait_seconds())

    def test_first_prompt_generates_title_without_blocking_follow_up(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        self.plugin.select_group(group_id)
        topic_id = self.plugin.topic_id
        prompt = "请帮我分析一下最近群聊侧栏布局和消息渲染的问题"
        self.action("send", value=prompt)
        config = self.title_config_request()
        self.assertEqual(config["params"], {})
        tabs = find_ui(self.render()["main_header"], kind="tab_strip")
        self.assertEqual(tabs["items"][0]["label"], prompt[:18])
        self.reply(config, {"enabled": True})
        request, = self.frames()
        self.assertEqual(request["method"], "core.generate_session_title")
        self.assertEqual(request["params"], {"text": prompt, "apply": False, "max_chars": 20})
        self.action("send", value="再看看筛选条")
        self.assertFalse(any(f.get("method") == "core.get_title_generation_config"
                             for f in self.frames(include_title_config=True)))
        self.assertEqual(store.list_messages(group_id)[-1]["content"], "再看看筛选条")
        self.render()
        self.reply(request, {"title": "群聊界面优化", "applied": False})
        roots = self.render()
        self.assertIn("left_sidebar", roots)
        self.assertEqual(find_ui(roots["main_header"], kind="tab_strip")["items"][0]["label"], "群聊界面优化")
        self.assertFalse(store.get_topic(topic_id)["title_custom"])

    def test_bot_first_post_generates_topic_title_once_and_respects_manual_rename(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        for rename in (False, True):
            with self.subTest(rename=rename):
                topic_id = store.create_topic(group_id)["id"]
                self.plugin.select_group(group_id, topic_id)
                prompt = "分析最近的构建失败"
                self.plugin.handle_frame({"id": "bot-post", "method": "mcp.call_tool", "params": {
                    "tool_name": "post_group_message", "caller": "bot",
                    "arguments": {"group_id": group_id, "topic_id": topic_id, "content": prompt},
                }})
                frames = self.frames(include_title_config=True)
                response, = [f for f in frames if f.get("id") == "bot-post"]
                self.assertEqual(response["result"]["structured_content"]["message"]["sender_type"], "bot")
                config, = [f for f in frames if f.get("method") == "core.get_title_generation_config"]
                self.reply(config, {"enabled": True})
                request, = self.frames()
                self.assertEqual(request["method"], "core.generate_session_title")
                self.assertEqual(request["params"], {"text": prompt, "apply": False, "max_chars": 20})
                if rename:
                    self.tab_action(self.render()["main_header"], "rename", topic_id)
                    dialog, = self.frames()
                    self.reply(dialog, {"submitted": True, "values": {"title": "手动标题"}})
                self.reply(request, {"title": "构建排障", "applied": False})
                self.action("send", value="继续检查日志")
                self.assertEqual(store.list_messages(group_id, topic_id=topic_id)[-1]["sender_type"], "user")
                self.assertFalse(any(f.get("method") in {"core.get_title_generation_config", "core.generate_session_title"}
                                     for f in self.frames(include_title_config=True)))
                topic = store.get_topic(topic_id)
                self.assertEqual(topic["title"], "手动标题" if rename else "构建排障")
                self.assertEqual(topic["title_custom"], rename)

    def test_manual_topic_name_wins_over_pending_generation(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        self.plugin.select_group(group_id)
        self.action("send", value="请检查")
        config = self.title_config_request()
        self.reply(config, {"enabled": True})
        request, = self.frames()
        self.tab_action(self.render()["main_header"], "rename")
        dialog, = self.frames()
        self.reply(dialog, {"submitted": True, "values": {"title": "人工命名"}})
        self.reply(request, {"title": "迟到的标题"})
        topic = store.get_topic(self.plugin.topic_id)
        self.assertTrue(topic["title_custom"])
        self.assertEqual(topic["title"], "人工命名")

    def test_topic_title_silently_falls_back_when_disabled_unsupported_or_failed(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        for case in ("disabled", "unsupported", "failed", "empty"):
            with self.subTest(case=case):
                topic_id = store.create_topic(group_id)["id"]
                self.plugin.select_group(group_id, topic_id)
                self.action("send", value="检查界面")
                config = self.title_config_request()
                if case == "unsupported":
                    self.plugin.handle_frame({"id": config["id"], "ok": False, "error": {"code": "not_found"}})
                else:
                    self.reply(config, {"enabled": case != "disabled"})
                if case in ("failed", "empty"):
                    request, = self.frames()
                    if case == "failed":
                        self.plugin.handle_frame({"id": request["id"], "ok": False, "error": {"code": "failed"}})
                    else:
                        self.reply(request, {"title": "  "})
                self.assertEqual(self.frames(), [])
                self.assertEqual(store.get_topic(topic_id)["title"], "检查界面")

    def test_topic_tabs_preserve_draft_paging_and_rename(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        member = store.add_member(group_id, "审查", "runner", max_concurrency=2)
        self.plugin.select_group(group_id)
        first = self.plugin.topic_id
        message = store.append_message(group_id, "user", "你", "@审查[high] 核对 Apple Silicon")
        self.assertEqual(store.get_topic(first)["title"], "核对 Apple Silicon")
        self.action("select_member", slot="popover", member_id=member["id"])
        self.plugin.before_id = message["id"] + 1
        self.plugin.reply_to_msg_id = message["id"]
        roots = self.render()
        main = roots["main_view"]
        composer = find_ui(main, key=ui.COMPOSER_KEY)
        self.action(composer["action_id"], value="保留的草稿")
        anchor = find_ui(main, key="chat_scroll")["anchor_key"]
        self.tab_action(roots["main_header"], "add")
        second = self.plugin.topic_id
        self.assertIsNone(self.plugin.reply_to_msg_id)
        self.assertIsNone(self.plugin.before_id)
        roots = self.render()
        main = roots["main_view"]
        self.assertEqual(find_ui(main, key=ui.COMPOSER_KEY)["value"], "")
        self.tab_action(roots["main_header"], "rename")
        dialog = next(frame for frame in self.frames() if frame.get("method") == "ui.show_dialog")
        self.reply(dialog, {"submitted": True, "values": {"title": "自定义标题"}})
        store.append_message(group_id, "bot", "Bot", "不覆盖手动标题")
        self.assertEqual(store.get_topic(second)["title"], "自定义标题")
        self.tab_action(self.render()["main_header"], "select", first)
        main = self.render()["main_view"]
        self.assertIsNone(self.plugin.selected_member)
        self.assertEqual(self.plugin.before_id, message["id"] + 1)
        self.assertEqual(self.plugin.reply_to_msg_id, message["id"])
        self.assertEqual(find_ui(main, key="chat_scroll")["anchor_key"], anchor)
        self.assertEqual(find_ui(main, key=ui.COMPOSER_KEY)["value"], "保留的草稿")

    def test_close_empty_tabs_preserves_other_drafts_and_deletes_unbound_slots(self):
        store = self.plugin.store
        group = store.create_group("研发", "ws")
        gid, first = group["id"], group["topic_id"]
        member = store.add_member(gid, "执行", "runner", max_concurrency=2)
        self.plugin.select_group(gid)
        self.plugin.composer_draft = "保留草稿"
        self.tab_action(self.render()["main_header"], "add")
        second = self.plugin.topic_id
        store.get_or_create_instance(member["id"], 1, topic_id=second)
        self.plugin.dirty_unread_sessions[second] = {}
        header = self.render()["main_header"]
        items = find_ui(header, key="topic-tabs")["items"]
        self.assertEqual([(i["label"], i["closable"], i["close_tooltip"]) for i in items],
                         [("新话题", True, "关闭话题")] * 2)
        self.tab_action(header, "close")
        self.assertIsNone(store.get_topic(second))
        self.assertNotIn((gid, second), self.plugin.main_pages)
        self.assertNotIn(second, self.plugin.dirty_unread_sessions)
        self.assertEqual((self.plugin.topic_id, self.plugin.composer_draft), (first, "保留草稿"))
        self.tab_action(self.render()["main_header"], "add")
        third = self.plugin.topic_id
        self.tab_action(self.render()["main_header"], "select", first)
        self.assertIn((gid, third), self.plugin.main_pages)
        result, _ = self.mcp_call("archive_topic", group_id=gid, topic_id=third)
        self.assertEqual(result["topic"]["status"], "deleted")
        self.assertNotIn((gid, third), self.plugin.main_pages)
        self.assertEqual(self.plugin.composer_draft, "保留草稿")
        result, _ = self.mcp_call("archive_topic", group_id=gid, topic_id=first)
        self.assertEqual(result["topic"]["status"], "deleted")
        replacement, = store.list_topics(gid)
        self.assertEqual(replacement["id"], self.plugin.topic_id)
        self.assertEqual((replacement["title"], replacement["title_auto"]), ("新话题", 1))
        self.assertNotIn((gid, first), self.plugin.main_pages)

    def test_bound_session_or_message_keeps_topic_archivable(self):
        store = self.plugin.store
        group = store.create_group("研发", "ws")
        gid, first = group["id"], group["topic_id"]
        member = store.add_member(gid, "执行", "runner")
        store.update_member(member["id"], session_id="bound")
        self.plugin.select_group(gid)
        for topic_id in (first, None):
            if topic_id is None:
                topic_id = self.plugin.topic_id
                store.append_message(gid, "system", "系统", "通知")
            header = self.render()["main_header"]
            item, = find_ui(header, key="topic-tabs")["items"]
            self.assertTrue(item["closable"])
            self.assertEqual(item["close_tooltip"], "归档话题")
            self.tab_action(header, "close")
            self.assertEqual(store.get_topic(topic_id)["status"], "archived")
            self.assertEqual(store.get_topic(self.plugin.topic_id)["title"], "新话题")
        self.assertEqual(store.get_member(member["id"], topic_id=first)["session_id"], "bound")

    def test_inactive_tab_rename_and_archive_preserve_current_topic_and_draft(self):
        store = self.plugin.store
        group = store.create_group("研发", "ws")
        other = store.create_group("其他群", "ws")
        first = group["topic_id"]
        store.append_message(group["id"], "user", "你", "保留记录")
        current = store.create_topic(group["id"])["id"]
        self.plugin.select_group(group["id"])
        self.plugin.composer_draft = "保留草稿"
        revision = self.plugin.composer_revision
        self.tab_action(self.render()["main_header"], "rename", first)
        dialog = next(frame for frame in self.frames() if frame.get("method") == "ui.show_dialog")
        self.assertEqual(dialog["params"]["fields"][0]["default"], store.get_topic(first)["title"])
        title = "跨工作区联调与异常恢复流程设计评审及后续跟踪"
        self.reply(dialog, {"submitted": True, "values": {"title": title}})
        header = self.render()["main_header"]
        strip = find_ui(header, key="topic-tabs")
        self.assertEqual(strip["active_id"], current)
        self.assertEqual(strip["items"][0]["label"], title)
        self.assertEqual(strip["items"][0]["tooltip"], title)
        self.assertIn("双击重命名", strip["items"][1]["tooltip"])
        self.tab_action(header, "close", first)
        self.assertEqual(store.get_topic(first)["status"], "archived")
        strip = find_ui(self.render()["main_header"], key="topic-tabs")
        self.assertEqual([item["id"] for item in strip["items"]], [current])
        self.assertEqual(strip["active_id"], current)
        self.assertEqual((self.plugin.topic_id, self.plugin.composer_revision), (current, revision))
        self.assertEqual(self.plugin.composer_draft, "保留草稿")
        for topic_id in (first, other["topic_id"], "missing"):
            for action in ("rename_topic", "archive_topic", "select_topic"):
                self.action(action, slot="main_header", group_id=group["id"], topic_id=topic_id)
        self.assertEqual(self.frames(), [])
        self.assertEqual(self.plugin.topic_id, current)
        self.assertEqual(store.get_topic(other["topic_id"])["status"], "active")

    def test_rename_dialog_cannot_change_topic_archived_before_submit(self):
        store = self.plugin.store
        group = store.create_group("研发", "ws")
        self.plugin.select_group(group["id"])
        store.append_message(group["id"], "user", "你", "保留记录")
        topic = store.get_topic(self.plugin.topic_id)
        self.tab_action(self.render()["main_header"], "rename")
        dialog = next(frame for frame in self.frames() if frame.get("method") == "ui.show_dialog")
        self.mcp_call("archive_topic", group_id=group["id"], topic_id=topic["id"])
        self.reply(dialog, {"submitted": True, "values": {"title": "过期修改"}})
        archived = store.get_topic(topic["id"])
        self.assertEqual(archived["status"], "archived")
        self.assertEqual(archived["title"], topic["title"])
        self.assertNotEqual(self.plugin.topic_id, topic["id"])

    def test_archive_running_topic_confirms_and_history_reuses_bound_session(self):
        group_id, sid, request_id = self.start_bound_group_turn()
        store = self.plugin.store
        old = self.plugin.topic_id
        active = next(iter(self.plugin.orchestrator.turns.values()))
        self.tab_action(self.render()["main_header"], "close")
        dialog, = self.frames()
        self.assertEqual(dialog["params"]["submit_label"], "停止并归档")
        self.assertEqual(store.get_topic(old)["status"], "active")
        self.reply(dialog, {"submitted": True, "values": {}})
        self.assertIn({"request_id": request_id}, [
            frame["params"] for frame in self.frames() if frame.get("method") == "core.cancel_request"
        ])
        self.assertEqual(store.get_message(active.message_id)["status"], "cancelled")
        self.assertNotEqual(old, self.plugin.topic_id)
        self.assertEqual([topic["id"] for topic in store.list_topics(group_id, status="active")], [self.plugin.topic_id])
        self.assertEqual(store.member_for_session(sid)["topic_id"], old)
        history = self.open_history()
        item = find_ui(history, key=f"history-topic-{old}")
        self.assertTrue(find_ui(item, value="已归档"))
        self.click(item, "history_open_topic", slot="command_tab")
        detail = self.render()["command_tab"]
        self.click(detail, "history_continue", slot="command_tab")
        close = next(f for f in self.frames() if f.get("method") == "ui.set_surface")
        self.assertEqual(close["params"], {"entry_id": "view_options", "mode": "tab", "open": False})
        self.assertEqual(self.plugin.topic_id, old)
        self.assertEqual(store.get_topic(old)["status"], "active")
        self.action("send", value="继续前面的工作")
        sent = next(frame for frame in self.frames() if frame.get("method") == "core.send_prompt")
        self.assertEqual(sent["params"]["session_id"], sid)

    def test_resume_deleted_session_uses_topic_summary_and_bounded_completed_history(self):
        group_id, sid, request_id = self.start_bound_group_turn()
        store = self.plugin.store
        old = self.plugin.topic_id
        self.session_event(sid, request_id, "assistant_delta", text="第一次运行的结果")
        self.session_event(sid, request_id, "completed")
        self.frames()
        covered = store.append_message(group_id, "user", "你", "已由摘要覆盖的消息")
        with store.connection:
            store.connection.execute(
                "UPDATE group_topics SET summary = ?, summary_until_msg_id = ? WHERE id = ?",
                ("此前的设计决策", covered["id"], old),
            )
        store.append_message(group_id, "user", "你", "超过恢复预算的早期消息")
        for index in range(22):
            store.append_message(group_id, "user", "你", f"长历史 {index:02d} " + "长" * 2000)
        store.append_message(group_id, "member", "开发", "最近完成的记录")
        store.append_message(group_id, "member", "开发", "失败记录不恢复", status="failed")
        self.tab_action(self.render()["main_header"], "close")
        active = self.plugin.topic_id
        self.assertNotEqual(active, old)
        store.append_message(group_id, "user", "你", "另一话题独有内容")
        self.plugin.handle_frame({"event": "core.session_deleted", "params": {"session_id": sid}})
        self.frames()

        history = self.open_history()
        self.click(find_ui(history, key=f"history-topic-{old}"), "history_open_topic", slot="command_tab")
        self.click(self.render()["command_tab"], "history_continue", slot="command_tab")
        self.assertEqual(self.plugin.topic_id, old)
        self.action("send", value="继续验收")
        created = next(frame for frame in self.frames() if frame.get("method") == "core.create_session")
        self.reply(created, {"id": "new-restored-session"})
        sent = next(frame for frame in self.frames() if frame.get("method") == "core.send_prompt")
        self.assertEqual(sent["params"]["session_id"], "new-restored-session")
        prompt = sent["params"]["prompt"]
        for text in ("此前的设计决策", "[恢复话题历史]", "最近完成的记录", "继续验收"):
            self.assertIn(text, prompt)
        for text in ("已由摘要覆盖的消息", "超过恢复预算的早期消息", "另一话题独有内容", "失败记录不恢复"):
            self.assertNotIn(text, prompt)
        self.assertLess(len(prompt.encode("utf-8")), 26_000)
        self.assertEqual(store.member_for_session("new-restored-session")["topic_id"], old)

    def test_topic_session_tag_targets_archived_topic(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        member = store.add_member(group_id, "开发", "runner")
        topic_id = member["topic_id"]
        store.update_member(member["id"], session_id="old-topic-session")
        store.update_topic(topic_id, title="旧版验收")
        self.plugin.select_group(group_id)
        self.tab_action(self.render()["main_header"], "close")
        self.assertNotEqual(self.plugin.topic_id, topic_id)
        self.plugin.sync_session_tags()
        request = next(frame for frame in self.frames() if frame.get("method") == "ui.set_session_tags")
        tag, = request["params"]["tags"]
        self.assertEqual(tag["item"]["label"], "研发 · 旧版验收 · 开发")
        self.assertEqual(tag["item"]["payload"], {"group_id": group_id, "topic_id": topic_id})
        self.action(tag["item"]["action_id"], **tag["item"]["payload"])
        self.assertEqual(self.plugin.topic_id, topic_id)
        self.assertEqual(store.get_topic(topic_id)["status"], "active")
        self.assertEqual(store.member_for_session("old-topic-session")["topic_id"], topic_id)

    def test_mcp_topic_tools_and_caller_inference_scope_relay_and_history(self):
        group_id, sid, request_id = self.start_bound_group_turn()
        store = self.plugin.store
        relay = self.plugin.orchestrator
        first = self.plugin.topic_id
        member = store.member_for_session(sid)
        created, frames = self.mcp_call("create_topic", group_id=group_id, title="并行验收")
        second = created["topic_id"]
        self.assertEqual(created["topic"]["title"], "并行验收")
        self.assertEqual(self.plugin.topic_id, second)
        self.assertFalse(any(frame.get("method") == "core.cancel_request" for frame in frames))
        store.update_execution(store.get_execution(member["id"], None, topic_id=second), session_id="second-session")
        self.plugin.sessions["second-session"] = {
            "id": "second-session", "status": "idle", "model": "model", "thinking_level": "high",
        }
        second_post = relay.post_message(group_id, "验收第二话题")
        prompt, = self.frames()
        self.reply(prompt, {"request_id": "second-request"})
        second_run = second_post["relay_run_id"]
        roots = self.render()
        self.assertEqual([node["kind"] for node in roots["main_view"]["children"]],
                         ["chat_timeline", "chat_composer"])
        tab = find_ui(roots["main_header"], key="topic-tabs")["items"][0]
        self.assertEqual((tab["id"], tab["dot_tone"], tab["dot_pulse"]), (first, "info", True))
        self.assertIn("运行中", tab["tooltip"])

        posted, _ = self.mcp_call("post_group_message", caller=sid, group_id=group_id, content="第一话题进度")
        self.assertEqual(posted["message"]["topic_id"], first)
        self.assertEqual(posted["message"]["session_id"], sid)
        second_turn = relay.turns[(second, member["id"])]
        second_turn_before = (
            second_turn.posted_to_group, second_turn.delegated_via_post,
            list(second_turn.posted_return_ids), second_turn.session_id, second_turn.request_id,
        )
        second_run_before = store.get_run(second_run)
        explicit, _ = self.mcp_call("post_group_message", caller=sid, group_id=group_id, topic_id=second,
                                    content="第二话题进度")
        self.assertEqual(explicit["message"]["topic_id"], second)
        self.assertEqual(explicit["message"]["sender_type"], "member")
        self.assertEqual(explicit["message"]["sender_name"], "开发（跨话题）")
        self.assertIsNone(explicit["message"]["sender_id"])
        self.assertIsNone(explicit["message"]["instance_slot"])
        self.assertIsNone(explicit["message"]["session_id"])
        self.assertEqual(
            (second_turn.posted_to_group, second_turn.delegated_via_post,
             list(second_turn.posted_return_ids), second_turn.session_id, second_turn.request_id),
            second_turn_before,
        )
        second_run_after = store.get_run(second_run)
        self.assertEqual(second_run_after["status"], second_run_before["status"])
        self.assertEqual(second_run_after["return_results"], second_run_before["return_results"])
        self.assertEqual(second_run_after["pending_queue"], second_run_before["pending_queue"])
        for options, expected in (({"caller": sid, "current_topic_only": True}, {first}),
                                  ({"topic_id": second, "current_topic_only": True}, {second}),
                                  ({"caller": sid, "topic_id": second, "current_topic_only": True}, {second}),
                                  ({"caller": sid}, {first}),
                                  ({"all_topics": True}, {first, second})):
            result, _ = self.mcp_call("read_group_messages", group_id=group_id, **options)
            self.assertEqual({row["topic_id"] for row in result["messages"]}, expected)
        search, _ = self.mcp_call("search_group_messages", group_id=group_id, topic_id=second, query="进度")
        self.assertEqual([row["id"] for row in search["messages"]], [explicit["message"]["id"]])
        search, _ = self.mcp_call("search_group_messages", caller=sid, group_id=group_id, query="进度")
        self.assertEqual([row["id"] for row in search["messages"]], [posted["message"]["id"]])
        config, _ = self.mcp_call("get_group", caller=sid, group_id=group_id)
        self.assertEqual(config["topic"]["id"], first)
        self.assertEqual(config["members"][0]["session_id"], sid)
        self.assertNotIn(second_run, {run["id"] for run in config["relay_runs"]})

        _, frames = self.mcp_call("stop_member", caller=sid, group_id=group_id, member_name="开发")
        self.assertEqual([frame["params"]["request_id"] for frame in frames
                          if frame.get("method") == "core.cancel_request"], [request_id])
        self.assertIn((second, member["id"]), relay.turns)
        pending = store.create_run(group_id, posted["message"]["id"], "targeted")
        stopped, _ = self.mcp_call("stop_group_relay", caller=sid, group_id=group_id)
        self.assertEqual(stopped["stopped"], 1)
        self.assertEqual(store.get_run(pending["id"])["status"], "stopped")
        self.assertEqual(store.get_run(second_run)["status"], "active")

        archived, _ = self.mcp_call("archive_topic", group_id=group_id, topic_id=first)
        self.assertEqual(archived["topic"]["status"], "archived")
        topics, _ = self.mcp_call("list_topics", group_id=group_id)
        self.assertEqual({topic["id"]: topic["status"] for topic in topics["topics"]},
                         {first: "archived", second: "active"})
        posted, _ = self.mcp_call("post_group_message", caller=sid, group_id=group_id, content="从原会话继续")
        self.assertEqual(posted["message"]["topic_id"], first)
        self.assertEqual(store.get_topic(first)["status"], "active")
        self.assertEqual(self.plugin.topic_id, second)
        self.mcp_call("archive_topic", group_id=group_id, topic_id=first)
        reopened, _ = self.mcp_call("reopen_topic", group_id=group_id, topic_id=first)
        self.assertEqual(reopened["topic"]["status"], "active")
        self.assertEqual(self.plugin.topic_id, first)
        previous, _ = self.mcp_call("start_new_topic", group_id=group_id)
        self.assertEqual(previous["stopped_runs"], 0)
        self.assertEqual(self.plugin.topic_id, previous["topic_id"])
        self.assertEqual(store.get_run(second_run)["status"], "active")

    def test_shared_runner_requires_a_topic_or_a_group_owned_reference(self):
        store = self.plugin.store
        group = store.create_group("研发", "ws")
        group_id, first = group["id"], group["topic_id"]
        store.add_member(group_id, "开发", "runner")
        self.plugin.select_group(group_id)
        first_message = store.append_message(group_id, "user", "你", "第一话题")
        single, _ = self.mcp_call("post_group_message", caller="local-runner", group_id=group_id, content="单话题兼容")
        self.assertEqual(single["message"]["topic_id"], first)
        second = self.mcp_call("start_new_topic", group_id=group_id)[0]["topic_id"]
        second_message = store.append_message(group_id, "user", "你", "第二话题")
        second_run = store.create_run(group_id, second_message["id"], "targeted")
        other = store.create_group("另一群", "ws")
        other_message = store.append_message(other["id"], "user", "你", "另一群消息")
        other_run = store.create_run(other["id"], other_message["id"], "targeted")
        for tool, args in (
            ("post_group_message", {"content": "未知目标"}),
            ("stop_group_relay", {}),
            ("stop_member", {"member_name": "开发"}),
        ):
            with self.subTest(tool=tool), self.assertRaisesRegex(ValueError, "显式传入 topic_id"):
                mcp.call_tool(self.plugin, {"tool_name": tool, "caller": "local-runner",
                                           "arguments": {"group_id": group_id, **args}})
        resolved, _ = self.mcp_call("post_group_message", caller="local-runner", group_id=group_id,
                                    content="回复首个话题", reply_to_msg_id=first_message["id"])
        self.assertEqual(resolved["message"]["topic_id"], first)
        explicit, _ = self.mcp_call("post_group_message", caller="local-runner", group_id=group_id,
                                    content="显式回复首个话题", topic_id=first)
        self.assertEqual(explicit["message"]["topic_id"], first)
        first_run = store.create_run(group_id, first_message["id"], "targeted")
        stopped, _ = self.mcp_call("stop_group_relay", caller="local-runner", group_id=group_id,
                                   run_id=first_run["id"])
        self.assertEqual(stopped["stopped"], 1)
        self.assertEqual(store.get_run(second_run["id"])["status"], "active")
        for tool, args, error in (
            ("post_group_message", {"content": "越界", "reply_to_msg_id": other_message["id"]}, ValueError),
            ("post_group_message", {"content": "冲突", "topic_id": second, "reply_to_msg_id": first_message["id"]}, ValueError),
            ("stop_group_relay", {"run_id": other_run["id"]}, KeyError),
            ("stop_group_relay", {"topic_id": first, "run_id": second_run["id"]}, KeyError),
            ("get_group", {"topic_id": other["topic_id"]}, ValueError),
        ):
            with self.subTest(tool=tool, args=args), self.assertRaises(error):
                mcp.call_tool(self.plugin, {"tool_name": tool, "caller": "local-runner",
                                           "arguments": {"group_id": group_id, **args}})
        schema = next(tool["input_schema"] for tool in mcp.TOOLS if tool["name"] == "start_new_topic")
        self.assertEqual(set(schema["properties"]), {"group_id"})

    def test_mcp_slot_member_post_uses_real_name_and_does_not_wake_lead(self):
        store = self.plugin.store
        group = store.create_group("研发", "ws")
        group_id, topic_id = group["id"], group["topic_id"]
        lead = store.add_member(group_id, "规划者", "runner", is_lead=True)
        codex = store.add_member(group_id, "Codex执行者", "runner", max_concurrency=2)
        reviewer = store.add_member(group_id, "验收者", "runner", max_concurrency=2)
        self.plugin.select_group(group_id)

        codex_slot1 = store.get_or_create_instance(codex["id"], 1, topic_id=topic_id)
        reviewer_slot1 = store.get_or_create_instance(reviewer["id"], 1, topic_id=topic_id)
        store.update_instance(codex_slot1["id"], session_id="codex-s1")
        store.update_instance(reviewer_slot1["id"], session_id="reviewer-s1")
        self.plugin.sessions["codex-s1"] = {"id": "codex-s1", "status": "idle", "thinking_level": "high"}
        self.plugin.sessions["reviewer-s1"] = {"id": "reviewer-s1", "status": "idle", "thinking_level": "high"}
        self.assertEqual(store.get_group(group_id)["lead_member_id"], lead["id"])

        for sid, expected_member, expected_name in (
            ("codex-s1", codex, "Codex执行者-1"),
            ("reviewer-s1", reviewer, "验收者-1"),
        ):
            posted, frames = self.mcp_call(
                "post_group_message", caller=sid, group_id=group_id, topic_id=topic_id,
                content="普通进度同步（无 @）",
            )
            message = posted["message"]
            self.assertEqual(message["sender_type"], "member")
            self.assertEqual(message["sender_id"], expected_member["id"])
            self.assertEqual(message["instance_slot"], 1)
            self.assertEqual(message["session_id"], sid)
            self.assertEqual(message["sender_name"], expected_name)
            self.assertEqual(message["mentions"], [])
            self.assertIsNone(message["relay_run_id"])
            self.assertEqual(posted["dispatches"], [])
            self.assertFalse(any(
                frame.get("method") in {"core.create_session", "core.send_prompt", "core.submit_follow_up"}
                for frame in frames
            ))
        self.assertEqual(store.list_runs(group_id, topic_id=topic_id), [])

    def test_mcp_slot_member_steer_keeps_delegated_via_post_and_auto_return_to_lead(self):
        store = self.plugin.store
        relay = self.plugin.orchestrator
        group = store.create_group("研发", "ws")
        group_id, topic_id = group["id"], group["topic_id"]
        lead = store.add_member(group_id, "规划者", "runner", is_lead=True)
        codex = store.add_member(group_id, "Codex执行者", "runner", max_concurrency=2)
        self.plugin.select_group(group_id)

        store.update_execution(store.get_execution(lead["id"], None, topic_id=topic_id), session_id="lead-s")
        self.plugin.sessions["lead-s"] = {"id": "lead-s", "status": "idle", "thinking_level": "high"}
        for slot in (1, 2):
            instance = store.get_or_create_instance(codex["id"], slot, topic_id=topic_id)
            sid = f"codex-s{slot}"
            store.update_instance(instance["id"], session_id=sid)
            self.plugin.sessions[sid] = {"id": sid, "status": "idle", "thinking_level": "high"}

        # Lead 发起派单，两个槽位同时运行在同一 run 中。
        trigger = relay.post_message(group_id, "开始迭代")
        run_id = trigger["relay_run_id"]
        lead_req, = [f for f in self.frames() if f.get("method") == "core.send_prompt"]
        self.reply(lead_req, {"request_id": "lead-r1"})
        self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
            "session_id": "lead-s", "request_id": "lead-r1",
            "kind": {"type": "assistant_delta", "text": "@Codex执行者-1 实现后端\n@Codex执行者-2 编写测试"},
        }}})
        self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
            "session_id": "lead-s", "request_id": "lead-r1",
            "kind": {"type": "completed"},
        }}})
        slot_reqs = [f for f in self.frames() if f.get("method") == "core.send_prompt"]
        self.assertEqual({f["params"]["session_id"] for f in slot_reqs}, {"codex-s1", "codex-s2"})
        for req in slot_reqs:
            sid = req["params"]["session_id"]
            self.reply(req, {"request_id": f"{sid}-r1"})

        turn_1 = relay.turns[(topic_id, f"{codex['id']}#1")]
        turn_2 = relay.turns[(topic_id, f"{codex['id']}#2")]
        self.assertTrue(turn_1.automatic)
        self.assertTrue(turn_2.automatic)

        # Codex执行者-1 以自身 session_id 插话 Codex执行者-2。
        self.plugin.handle_frame({"id": "steer-post", "method": "mcp.call_tool", "params": {
            "tool_name": "post_group_message", "caller": "codex-s1",
            "arguments": {
                "group_id": group_id, "topic_id": topic_id,
                "content": "@Codex执行者-2 请补充边界检查", "delivery_mode": "steer",
            },
        }})
        steer_frames = self.frames()
        follow_up = next(f for f in steer_frames if f.get("method") == "core.submit_follow_up")
        self.assertEqual(follow_up["params"]["session_id"], "codex-s2")
        self.assertEqual(follow_up["params"]["mode"], "steer")
        self.reply(follow_up, {"outcome": "steered", "request_id": "codex-s2-r1"})
        steer_resp = next(f for f in self.frames() if f.get("id") == "steer-post")
        steer_msg = steer_resp["result"]["structured_content"]["message"]
        self.assertEqual(steer_msg["sender_name"], "Codex执行者-1")
        self.assertEqual(steer_msg["sender_id"], codex["id"])
        self.assertEqual(steer_msg["instance_slot"], 1)
        self.assertEqual(steer_msg["relay_run_id"], run_id)
        self.assertTrue(turn_1.delegated_via_post)

        # 槽位 1 完成（不提前汇回 Lead）；槽位 2 原轮次完成后仍等待原生 steer 追问轮次，全部完成后才触发唯一一次自动汇回 Lead。
        self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
            "session_id": "codex-s1", "request_id": "codex-s1-r1",
            "kind": {"type": "assistant_delta", "text": "后端已完成"},
        }}})
        self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
            "session_id": "codex-s1", "request_id": "codex-s1-r1",
            "kind": {"type": "completed"},
        }}})
        self.assertFalse(any(f.get("method") == "core.send_prompt" for f in self.frames()))

        self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
            "session_id": "codex-s2", "request_id": "codex-s2-r1",
            "kind": {"type": "assistant_delta", "text": "测试已完成"},
        }}})
        self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
            "session_id": "codex-s2", "request_id": "codex-s2-r1",
            "kind": {"type": "completed"},
        }}})
        self.assertFalse(any(f.get("method") == "core.send_prompt" for f in self.frames()))

        self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
            "session_id": "codex-s2", "request_id": "codex-s2-r2",
            "kind": {"type": "prompt", "sender": follow_up["params"]["sender"]},
        }}})
        self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
            "session_id": "codex-s2", "request_id": "codex-s2-r2",
            "kind": {"type": "assistant_delta", "text": "测试与边界检查已完成"},
        }}})
        self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
            "session_id": "codex-s2", "request_id": "codex-s2-r2",
            "kind": {"type": "completed"},
        }}})
        return_reqs = [f for f in self.frames() if f.get("method") == "core.send_prompt"]
        self.assertEqual(len(return_reqs), 1)
        self.assertEqual(return_reqs[0]["params"]["session_id"], "lead-s")
        self.assertIn("[接力汇回]", return_reqs[0]["params"]["prompt"])
        self.assertIn("[Codex执行者-2] 测试与边界检查已完成", return_reqs[0]["params"]["prompt"])
        self.assertNotIn(steer_msg["id"], store.get_run(run_id)["return_results"])
        self.reply(return_reqs[0], {"request_id": "lead-r2"})
        self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
            "session_id": "lead-s", "request_id": "lead-r2",
            "kind": {"type": "assistant_delta", "text": "已汇总完成"},
        }}})
        self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
            "session_id": "lead-s", "request_id": "lead-r2",
            "kind": {"type": "completed"},
        }}})
        self.assertFalse(any(f.get("method") == "core.send_prompt" for f in self.frames()))
        self.assertEqual(store.get_run(run_id)["status"], "completed")

    def test_mcp_read_defaults_distinguish_unbound_runners_from_bots(self):
        store = self.plugin.store
        group = store.create_group("研发", "ws")
        group_id, first = group["id"], group["topic_id"]
        store.append_message(group_id, "user", "你", "共同关键词 甲")
        second = store.create_topic(group_id)["id"]
        store.append_message(group_id, "user", "你", "共同关键词 乙")
        self.plugin.select_group(group_id)
        self.assertEqual(self.plugin.topic_id, second)
        for tool, args in (
            ("get_group", {}),
            ("read_group_messages", {}),
            ("read_group_messages", {"current_topic_only": True}),
            ("search_group_messages", {"query": "共同关键词"}),
        ):
            with self.subTest(tool=tool, args=args), self.assertRaisesRegex(ValueError, "topic_id"):
                mcp.call_tool(self.plugin, {"caller": "local-runner", "tool_name": tool,
                                           "arguments": {"group_id": group_id, **args}})

        state, _ = self.mcp_call("get_group", caller="bot", group_id=group_id)
        self.assertEqual(state["topic"]["id"], second)
        for tool, args, expected in (
            ("read_group_messages", {"current_topic_only": True}, {second}),
            ("read_group_messages", {}, {first, second}),
            ("search_group_messages", {"query": "共同关键词"}, {first, second}),
        ):
            with self.subTest(tool=tool, args=args):
                result, _ = self.mcp_call(tool, caller="bot", group_id=group_id, **args)
                self.assertEqual({row["topic_id"] for row in result["messages"]}, expected)
        for tool, args in (
            ("post_group_message", {"content": "等待指定话题"}),
            ("stop_member", {"member_name": "开发"}),
            ("stop_group_relay", {}),
        ):
            with self.subTest(bot_write=tool), self.assertRaisesRegex(ValueError, "topic_id"):
                mcp.call_tool(self.plugin, {"caller": "bot", "tool_name": tool,
                                           "arguments": {"group_id": group_id, **args}})

        for tool, args in (("read_group_messages", {}), ("search_group_messages", {"query": "共同关键词"})):
            result, _ = self.mcp_call(tool, caller="local-runner", group_id=group_id, all_topics=True, **args)
            self.assertEqual({row["topic_id"] for row in result["messages"]}, {first, second})
            scoped, _ = self.mcp_call(tool, caller="local-runner", group_id=group_id, topic_id=first, **args)
            self.assertEqual({row["topic_id"] for row in scoped["messages"]}, {first})
            with self.assertRaisesRegex(ValueError, "不能.*同时使用"):
                mcp.call_tool(self.plugin, {"caller": "local-runner", "tool_name": tool,
                                           "arguments": {"group_id": group_id, "all_topics": True,
                                                         "topic_id": first, **args}})
        with self.assertRaisesRegex(ValueError, "current_topic_only"):
            mcp.call_tool(self.plugin, {"caller": "local-runner", "tool_name": "read_group_messages",
                                       "arguments": {"group_id": group_id, "all_topics": True,
                                                     "current_topic_only": True}})

        store.archive_topic(group_id, first)
        result, _ = self.mcp_call("read_group_messages", caller="local-runner", group_id=group_id)
        self.assertEqual({row["topic_id"] for row in result["messages"]}, {first, second})
        scoped, _ = self.mcp_call("read_group_messages", caller="local-runner", group_id=group_id,
                                  current_topic_only=True)
        self.assertEqual({row["topic_id"] for row in scoped["messages"]}, {second})

    def test_consecutive_permission_saves_gate_send_open_and_paused_queue(self):
        store = self.plugin.store
        relay = self.plugin.orchestrator
        self.plugin.runners["runner"]["thinking_levels"] = ["low", "high"]
        for action, method in (("send", "core.send_prompt"), ("open", "app.navigate"),
                               ("resume", "core.resume_queue")):
            with self.subTest(action=action):
                group_id = store.create_group(action, "ws")["id"]
                self.plugin.select_group(group_id)
                member = store.add_member(group_id, "开发", "runner", model="model", is_lead=True,
                                          permission_mode="read_only", thinking_level="high")
                sid = f"session-{action}"
                store.update_member(member["id"], session_id=sid)
                original = {"id": sid, "status": "idle", "model": "model", "runner_id": "runner",
                            "permission_mode": "read_only", "thinking_level": "high"}
                self.plugin.sessions[sid] = original.copy()
                for permission, thinking in (("full_access", "low"), ("read_only", "high")):
                    self.plugin.open_member_form(store.get_member(member["id"]))
                    self.plugin.panel_member_form.update(permission_mode=permission, thinking_level=thinking)
                    self.plugin.save_member(group_id, {"mf_display_name": "开发", "mf_role_prompt": ""})
                    requests = [frame for frame in self.frames() if frame.get("method") == "core.update_session"]
                    if permission == "full_access":
                        initial, = requests
                        self.assertEqual(initial["params"], {"session_id": sid, "permission_mode": permission,
                                                            "thinking_level": thinking})
                    else:
                        self.assertEqual(requests, [])

                if action == "send":
                    self.action("send", value="@开发 立即处理")
                elif action == "open":
                    self.plugin.open_session(sid)
                else:
                    relay.host_queues[sid] = [{"id": "paused", "sender": "local"}]
                    self.plugin.handle_frame({"event": "core.session_updated", "params": {"session": original.copy()}})
                    relay.resume_queue(group_id, sid, topic_id=self.plugin.topic_id)
                self.assertEqual(self.frames(), [])
                self.assertEqual(self.plugin.sessions[sid]["permission_mode"], "read_only")

                # 宿主可能先发布升级后的快照。回执前，三个入口都不能据此推进。
                elevated = {**original, "permission_mode": "full_access", "thinking_level": "low"}
                self.plugin.handle_frame({"event": "core.session_updated", "params": {"session": elevated}})
                self.assertEqual(self.frames(), [])
                self.reply(initial, elevated)
                final, = self.frames()
                self.assertEqual(final["method"], "core.update_session")
                self.assertEqual(final["params"], {"session_id": sid, "permission_mode": "read_only",
                                                 "thinking_level": "high"})
                self.reply(final, original)
                dispatched, = self.frames()
                self.assertEqual(dispatched["method"], method)
                self.assertEqual(dispatched["params"]["session_id"], sid)
                self.assertEqual(self.plugin.sessions[sid]["permission_mode"], "read_only")
                self.assertEqual(self.plugin.sessions[sid]["thinking_level"], "high")

    def test_late_busy_after_idle_retries_downgrade_and_releases_waiting_prompt(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        member = store.add_member(group_id, "开发", "runner", model="model", thinking_level="high",
                                  permission_mode="full_access")
        sid = "downgrade"
        store.update_member(member["id"], session_id=sid)
        elevated = {"id": sid, "status": "idle", "runner_id": "runner", "model": "model",
                    "thinking_level": "high", "permission_mode": "full_access"}
        self.plugin.sessions[sid] = elevated.copy()
        self.plugin.select_group(group_id)
        self.plugin.open_member_form(store.get_member(member["id"]))
        self.plugin.panel_member_form["permission_mode"] = "read_only"
        self.plugin.save_member(group_id, {"mf_display_name": "开发", "mf_role_prompt": ""})
        initial, = [frame for frame in self.frames() if frame.get("method") == "core.update_session"]
        self.action("send", value="@开发 继续核对")
        idle = {"event": "core.session_updated", "params": {"session": elevated.copy()}}
        self.plugin.handle_frame(idle)
        self.assertEqual(self.frames(), [])

        error = {"ok": False, "error": {"code": "busy", "message": "旧轮次尚未结束"}}
        self.plugin.handle_frame({"id": initial["id"], **error})
        retry, = self.frames()
        self.assertEqual(retry["method"], "core.update_session")
        self.assertEqual(retry["params"], {"session_id": sid, "permission_mode": "read_only"})

        self.plugin.handle_frame({"id": retry["id"], **error})
        self.assertFalse(any(frame.get("method") for frame in self.frames()))
        self.plugin.handle_frame(idle)
        final, = self.frames()
        self.assertEqual(final["params"], retry["params"])
        self.reply(final, {**elevated, "permission_mode": "read_only"})
        sent, = self.frames()
        self.assertEqual(sent["method"], "core.send_prompt")
        self.assertEqual(sent["params"]["session_id"], sid)
        self.assertEqual(self.plugin.sessions[sid]["permission_mode"], "read_only")

    def test_stopping_or_archiving_cancels_queue_resume_waiting_for_sync(self):
        store = self.plugin.store
        relay = self.plugin.orchestrator
        for action in ("archive", "stop", "stop_member"):
            with self.subTest(action=action):
                group = store.create_group(action, "ws")
                group_id, topic_id = group["id"], group["topic_id"]
                member = store.add_member(group_id, "开发", "runner", model="model", thinking_level="high",
                                          permission_mode="read_only")
                sid = f"paused-{action}"
                store.update_member(member["id"], session_id=sid)
                elevated = {"id": sid, "status": "idle", "runner_id": "runner", "model": "model",
                            "thinking_level": "high", "permission_mode": "full_access"}
                self.plugin.sessions[sid] = elevated.copy()
                relay.host_queues[sid] = [{"id": "paused", "sender": "local"}]
                self.plugin.handle_frame({"event": "core.session_updated", "params": {"session": elevated.copy()}})
                relay.resume_queue(group_id, sid, topic_id=topic_id)
                update, = self.frames()
                self.assertEqual(update["method"], "core.update_session")
                if action == "archive":
                    relay.archive_topic(group_id, topic_id)
                    self.assertEqual(store.get_topic(topic_id)["status"], "archived")
                    store.reopen_topic(group_id, topic_id)
                elif action == "stop":
                    relay.stop(group_id, topic_id=topic_id)
                else:
                    relay.stop_member(group_id, member["id"], topic_id=topic_id)
                removed, = self.frames()
                self.assertEqual(removed["method"], "core.remove_queued")
                # 宿主还没有确认移除队列，旧回调也不得恢复它。
                self.reply(update, {**elevated, "permission_mode": "read_only"})
                self.assertEqual(self.frames(), [])

    def test_open_archived_session_after_restart_reconciles_persisted_options(self):
        store = self.plugin.store
        group = store.create_group("研发", "ws")
        member = store.add_member(group["id"], "开发", "runner", model="model", max_concurrency=2,
                                  permission_mode="read_only", thinking_level="medium", service_tier="default")
        slot = store.get_or_create_instance(member["id"], 2)
        store.update_instance(slot["id"], session_id="archived")
        store.update_instance(slot["id"], delegated_thinking_level="low")
        store.archive_topic(group["id"], group["topic_id"])
        output = io.StringIO()
        restarted = AgentGroupPlugin(output)
        params = self.initial_frame["params"]
        snapshot = params["snapshot"]
        restarted.initialize({**params, "snapshot": {
            **snapshot,
            "runners": [{**snapshot["runners"][0], "thinking_levels": ["low", "medium", "high"]}],
            "sessions": [{"id": "archived", "status": "idle", "runner_id": "runner", "model": "model",
                          "permission_mode": "full_access", "thinking_level": "high", "service_tier": "priority"}],
        }})
        self.addCleanup(restarted.store.close)
        self.assertFalse(restarted.orchestrator._pending_option_sync)
        output.seek(0)
        output.truncate()
        restarted.open_session("archived")
        update, = [json.loads(line) for line in output.getvalue().splitlines()]
        self.assertEqual(update["method"], "core.update_session")
        self.assertEqual(update["params"], {"session_id": "archived", "permission_mode": "read_only",
                                            "thinking_level": "low", "service_tier": "default"})
        output.seek(0)
        output.truncate()
        restarted.handle_frame({"id": update["id"], "ok": True, "result": update["params"]})
        opened, = [json.loads(line) for line in output.getvalue().splitlines()]
        self.assertEqual((opened["method"], opened["params"]),
                         ("app.navigate", {"view": "command", "session_id": "archived"}))

    def test_member_options_sync_all_topic_slots_and_retry_archived_session_before_opening(self):
        store = self.plugin.store
        group = store.create_group("研发", "ws")
        group_id = group["id"]
        member = store.add_member(group_id, "开发", "runner", max_concurrency=2, model="model",
                                  permission_mode="full_access", thinking_level="high", service_tier="priority")
        archived = group["topic_id"]
        store.append_message(group_id, "user", "你", "历史任务")
        current = store.create_topic(group_id)["id"]
        store.archive_topic(group_id, archived)
        for topic_id, slot, sid, delegated in (
            (archived, 1, "archive-one", "high"),
            (archived, 2, "archive-two", "low"),
            (current, 1, "current-one", "high"),
            (current, 2, "offline-slot", "high"),
        ):
            instance = store.get_or_create_instance(member["id"], slot, topic_id=topic_id)
            store.update_instance(instance["id"], session_id=sid)
            store.update_instance(instance["id"], delegated_thinking_level=delegated)
            if sid != "offline-slot":
                self.plugin.sessions[sid] = {"id": sid, "status": "idle", "model": "model", "runner_id": "runner",
                                             "permission_mode": "full_access", "thinking_level": "high",
                                             "service_tier": "priority"}
        self.plugin.runners["runner"]["thinking_levels"] = ["low", "medium", "high"]
        self.plugin.select_group(group_id)
        self.plugin.open_member_form(store.get_member(member["id"]))
        self.plugin.panel_member_form.update(permission_mode="read_only", thinking_level="medium", service_tier=None)
        self.plugin.save_member(group_id, {"mf_display_name": "开发", "mf_role_prompt": ""})

        requests = {frame["params"]["session_id"]: frame for frame in self.frames()
                    if frame.get("method") == "core.update_session"}
        self.assertEqual(set(requests), {"archive-one", "archive-two", "current-one"})
        for sid, request in requests.items():
            options = {"permission_mode": "read_only", "service_tier": None,
                       "thinking_level": "low" if sid == "archive-two" else "medium"}
            self.assertEqual(request["params"], {"session_id": sid, **options})
            if sid == "archive-one":
                self.plugin.handle_frame({"id": request["id"], "ok": False,
                                          "error": {"code": "busy", "message": "暂不能更新"}})
                self.assertEqual(self.plugin.sessions[sid]["permission_mode"], "full_access")
                self.assertEqual(self.plugin.orchestrator._pending_option_sync[sid], options)
            else:
                self.reply(request, options)
                self.assertEqual(self.plugin.sessions[sid]["permission_mode"], "read_only")
        self.assertEqual(store.get_member(member["id"])["permission_mode"], "read_only")
        self.assertEqual(store.get_execution(member["id"], 2, topic_id=archived)["delegated_thinking_level"], "low")
        self.assertIsNone(store.get_execution(member["id"], 2, topic_id=current)["delegated_thinking_level"])
        self.assertEqual(store.get_execution(member["id"], 1, topic_id=archived)["session_id"], "archive-one")
        self.assertTrue(any(frame.get("event") == "app.toast" and frame["params"]["tone"] == "warning"
                            for frame in self.frames()))

        self.plugin.open_session("archive-one")
        [retry] = self.frames()
        self.assertEqual(retry["method"], "core.update_session")
        self.assertEqual(retry["params"], requests["archive-one"]["params"])
        self.reply(retry, {"permission_mode": "read_only", "thinking_level": "medium", "service_tier": None})
        [opened] = self.frames()
        self.assertEqual(opened["params"], {"view": "command", "session_id": "archive-one"})
        self.assertNotIn("archive-one", self.plugin.orchestrator._pending_option_sync)

    def test_legacy_topic_title_is_hidden_in_sidebar_separator_quote_and_history(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        store.add_member(group_id, "开发", "runner")
        store.append_message(group_id, "user", "你", "最早的消息")
        topic_id = store.create_topic(group_id)["id"]
        legacy_content = "新话题：旧库残留标题"
        separator = store.append_message(group_id, "system", "系统", legacy_content)["id"]
        self.plugin.select_group(group_id)

        roots = self.render()
        group_card = find_ui(roots["left_sidebar"], key=f"group-{group_id}")
        self.assertEqual(find_ui(group_card, value="系统：开启新话题")["kind"], "text")
        card = find_ui(roots["main_view"], key=f"msg-{separator}")
        self.assertEqual(find_ui(card, key="body")["text"], "开启新话题")
        self.assertNotIn(legacy_content, json.dumps(roots, ensure_ascii=False))

        store.append_message(group_id, "system", "系统", "另一条通知")
        posted, _ = self.mcp_call("post_group_message", group_id=group_id, content="已收到", reply_to_msg_id=separator)
        main = self.render()["main_view"]
        reply = find_ui(main, key=f"msg-{posted['message']['id']}")
        self.assertEqual(find_ui(reply, kind="quote")["label"], "系统 · 开启新话题")

        self.mcp_call("start_new_topic", group_id=group_id)
        history = self.open_history()
        topic = find_ui(history, key=f"history-topic-{topic_id}")
        self.assertEqual(find_ui(topic, style="label")["value"], "已收到")
        self.assertTrue(find_ui(topic, style="caption")["value"])
        self.assertEqual(find_ui(topic, kind="badge")["label"], "1 条消息")
        self.assertNotIn(legacy_content, json.dumps(history, ensure_ascii=False))
        self.assertEqual(store.get_message(separator)["content"], legacy_content)

    def test_member_form_only_blocks_changes_that_affect_busy_instances(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        member = store.add_member(group_id, "执行者", "runner", thinking_level="high", max_concurrency=3)
        self.plugin.select_group(group_id)
        sessions = {}
        for slot in (1, 3):
            instance = store.get_or_create_instance(member["id"], slot)
            session_id = f"实例会话{slot}"
            sessions[slot] = session_id
            store.update_instance(instance["id"], session_id=session_id)
            self.plugin.sessions[session_id] = {"status": "running"}
        self.slot_visible("command_tab", True)
        self.plugin.open_member_form(member)
        self.action("mf_max_concurrency", slot="command_tab", value="2")
        inputs = {"mf_display_name": "执行者", "mf_role_prompt": ""}
        with self.assertRaisesRegex(ValueError, "受影响的实例"):
            self.plugin.save_member(group_id, inputs)
        self.plugin.sessions[sessions[3]]["status"] = "completed"
        self.plugin.save_member(group_id, inputs)
        self.assertEqual(store.get_member(member["id"])["max_concurrency"], 2)
        self.assertIsNotNone(store.get_instance_by_session(sessions[1]))
        self.assertIsNone(store.get_instance_by_session(sessions[3]))
        self.plugin.open_member_form(store.get_member(member["id"]))
        with self.assertRaisesRegex(ValueError, "受影响的实例"):
            self.plugin.save_member(group_id, {**inputs, "mf_role_prompt": "重新分工"})

    def test_recent_message_window_expands_incrementally_and_survives_group_switch(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        other_id = store.create_group("测试", "ws")["id"]
        messages = [
            store.append_message(group_id, "user", "你", f"消息 #{index}")
            for index in range(1, 26)
        ]
        self.plugin.select_group(group_id)

        first = self.render()["main_view"]
        rendered_ids = [
            node["key"] for node in walk_ui(first)
            if isinstance(node.get("key"), str) and node["key"].startswith("msg-") and not node["key"].endswith("-body")
        ]
        self.assertEqual(rendered_ids, [f"msg-{item['id']}" for item in messages[-10:]])
        load_btn = find_ui(first, key="load-earlier")
        self.assertEqual(load_btn["label"], "加载更早的消息（剩余 15 条）")

        self.click(first, "load_earlier")
        second = self.render()["main_view"]
        rendered_ids = [
            node["key"] for node in walk_ui(second)
            if isinstance(node.get("key"), str) and node["key"].startswith("msg-") and not node["key"].endswith("-body")
        ]
        self.assertEqual(rendered_ids, [f"msg-{item['id']}" for item in messages[-20:]])
        self.assertEqual(find_ui(second, key="load-earlier")["label"], "加载更早的消息（剩余 5 条）")

        self.click(second, "load_earlier")
        third = self.render()["main_view"]
        rendered_ids = [
            node["key"] for node in walk_ui(third)
            if isinstance(node.get("key"), str) and node["key"].startswith("msg-") and not node["key"].endswith("-body")
        ]
        self.assertEqual(rendered_ids, [f"msg-{item['id']}" for item in messages])
        self.assertFalse(any(node.get("key") == "load-earlier" for node in walk_ui(third)))

        self.plugin.select_group(other_id)
        self.plugin.select_group(group_id)
        reopened = self.render()["main_view"]
        self.assertEqual(find_ui(reopened, key="chat_scroll"), find_ui(third, key="chat_scroll"))

    def test_only_current_topic_on_main_and_history_paginates_topics_and_messages(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        store.add_member(group_id, "开发", "runner")
        store.append_message(group_id, "user", "你", "初始话题内容")
        separators = []
        for idx in range(1, 7):
            sep = store.create_topic(group_id)["id"]
            separators.append(sep)
            count = 15 if idx == 5 else (12 if idx == 6 else 1)
            for msg_idx in range(1, count + 1):
                store.append_message(group_id, "user", "你", f"阶段{idx}-消息{msg_idx:02d}")

        self.plugin.select_group(group_id)
        main = self.render()["main_view"]
        serialized = json.dumps(main, ensure_ascii=False)
        self.assertEqual(find_ui(main, key="load-earlier")["label"], "加载更早的消息（剩余 2 条）")
        timeline = json.dumps(find_ui(main, kind="chat_timeline"), ensure_ascii=False)
        self.assertNotIn("阶段5", timeline)
        self.assertNotIn("初始话题内容", timeline)
        self.assertIn("阶段6-消息12", serialized)
        self.assertNotIn("阶段6-消息01", timeline)
        self.assertNotIn("open_history", serialized)
        self.assertNotIn("load_earlier_topics", serialized)

        history = self.open_history()
        topics = [node["payload"]["topic_id"] for node in walk_ui(history)
                  if node.get("action_id") == "history_open_topic"]
        self.assertEqual(topics, separators[-1:-6:-1])
        self.assertIn("阶段6-消息01", json.dumps(history, ensure_ascii=False))
        self.assertIn("进行中", json.dumps(history, ensure_ascii=False))
        self.click(history, "history_more_topics", slot="command_tab")
        history = self.render()["command_tab"]
        self.assertTrue(find_ui(history, key=f"history-topic-{store.list_topics(group_id)[0]['id']}"))
        self.assertNotIn("history_more_topics", json.dumps(history))

        stage5 = find_ui(history, key=f"history-topic-{separators[4]}")
        self.click(stage5, "history_open_topic", slot="command_tab")
        page = self.render()["command_tab"]
        self.assertIn("阶段5-消息15", json.dumps(page, ensure_ascii=False))
        self.assertNotIn("阶段5-消息05", json.dumps(page, ensure_ascii=False))
        self.assertEqual(find_ui(page, action_id="history_earlier")["label"], "加载更早的消息（剩余 5 条）")
        self.click(page, "history_earlier", slot="command_tab")
        page = self.render()["command_tab"]
        self.assertIn("阶段5-消息01", json.dumps(page, ensure_ascii=False))
        self.assertNotIn("阶段6", json.dumps(find_ui(page, key="history-topic-view"), ensure_ascii=False))
        self.click(page, "history_later", slot="command_tab")
        page = self.render()["command_tab"]
        self.assertIn("阶段5-消息15", json.dumps(page, ensure_ascii=False))
        find_ui(page, key="history-list")

    def test_history_topics_match_titles_and_filter_by_speaker_without_changing_main_topic(self):
        store = self.plugin.store
        group = store.create_group("检索", "ws")
        gid, old = group["id"], group["topic_id"]
        store.append_message(gid, "member", "设计", "方案稿")
        store.update_topic(old, title="视觉方案")
        store.archive_topic(gid, old)
        current = store.get_group(gid)["topic_id"]
        store.append_message(gid, "user", "你", "新方案")
        self.plugin.select_group(gid)
        history = self.open_history()
        self.click(history, "history_search", slot="command_tab", inputs={"history-query": "视觉"})
        matches = self.render()["command_tab"]
        find_ui(matches, key=f"history-topic-{old}")
        self.assertNotIn(f"history-topic-{current}", json.dumps(matches))
        self.click(matches, "history_search", slot="command_tab", inputs={"history-query": "方案"})
        self.click(matches, "history_sender", slot="command_tab", value="name:设计")
        matches = self.render()["command_tab"]
        self.assertNotIn(f"history-topic-{current}", json.dumps(matches))
        self.click(matches, "history_open_topic", slot="command_tab")
        preview = self.render()["command_tab"]
        find_ui(preview, value="只读预览")
        find_ui(preview, text="方案稿")
        self.assertEqual(self.plugin.topic_id, current)
        self.assertEqual(store.get_topic(old)["status"], "archived")

    def test_history_search_filters_and_opens_context_then_restores_results(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        old = []
        for index in range(16):
            old.append(store.append_message(
                group_id, "user" if index % 2 else "member", "你" if index % 2 else "开发-2",
                f"旧消息{index} 关键词",
            ))
        separator = store.create_topic(group_id)["id"]
        marker = store.append_message(group_id, "system", "系统", "新话题：关键词")
        latest = store.append_message(group_id, "bot", "Bot", "当前 关键词")
        self.plugin.select_group(group_id)

        history = self.open_history()
        self.assertNotIn("history_clear", json.dumps(history))
        self.click(history, "history_mode", slot="command_tab", value="search")
        self.click(history, "history_search", slot="command_tab", inputs={"history-query": " 关键词 "})
        results = self.render()["command_tab"]
        self.assertEqual(find_ui(results, key="history-mode")["selected"], "search")
        self.assertTrue(find_ui(results, key=f"history-match-{latest['id']}"))
        self.assertNotIn(f"history-match-{marker['id']}", json.dumps(results))
        self.click(results, "history_next_results", slot="command_tab")
        results = self.render()["command_tab"]
        self.assertTrue(find_ui(results, action_id="history_next_results")["disabled"])
        match = find_ui(results, key=f"history-match-{old[5]['id']}")
        self.assertEqual(find_ui(match, kind="badge")["label"], store.list_topics(group_id)[0]["title"])
        self.click(match, "history_open_topic", slot="command_tab")
        context = self.render()["command_tab"]
        for message in old[4:7]:
            self.assertTrue(find_ui(context, key=f"msg-{message['id']}"))
        highlight = find_ui(context, kind="box", surface="lane", tone="accent")
        self.assertFalse(highlight.get("accent_bar"))
        self.assertTrue(find_ui(highlight, value="搜索命中"))
        self.assertFalse(any(n.get("action_id") == "reply" for n in walk_ui(context)))
        self.assertTrue(find_ui(highlight, key=f"msg-{old[5]['id']}"))
        self.assertTrue(find_ui(context, action_id="history_earlier"))
        self.assertTrue(find_ui(context, action_id="history_later"))

        self.click(results, "history_sender", slot="command_tab", value="user")
        filtered = self.render()["command_tab"]
        self.assertEqual(len([node for node in walk_ui(filtered) if node.get("action_id") == "history_open_topic"]), 8)
        self.click(filtered, "history_sender", slot="command_tab", value="name:开发-2")
        filtered = self.render()["command_tab"]
        self.assertTrue(find_ui(filtered, key=f"history-match-{old[0]['id']}"))
        self.assertNotIn(f"history-match-{old[1]['id']}", json.dumps(filtered))
        query = find_ui(filtered, key="history-query")["action_id"]
        self.click(filtered, query, slot="command_tab", value="不存在的关键词")
        empty = self.render()["command_tab"]
        self.assertTrue(find_ui(empty, value="没有匹配的消息"))
        self.click(empty, "history_clear", slot="command_tab")
        cleared = self.render()["command_tab"]
        self.assertEqual(find_ui(cleared, key="history-query")["value"], "")
        self.assertNotEqual(find_ui(cleared, key="history-query")["action_id"], query)
        self.assertEqual(find_ui(cleared, key="history-sender")["selected"], "all")
        self.assertEqual(find_ui(cleared, key="history-mode")["selected"], "topics")
        self.assertTrue(find_ui(cleared, key=f"history-topic-{separator}"))
        self.action(query, slot="command_tab", value="旧输入框迟到的回车")
        self.assertEqual(self.render(), {})

    def test_copy_and_selection_share_message_cards_with_history(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        exact = "  **原文**\n第二行  "
        user = store.append_message(group_id, "user", "你", exact)
        image_only = store.append_message(group_id, "user", "你", "", images=[PNG])
        member = store.append_message(group_id, "member", "开发", "长回复" * 160,
                                      session_id="original", request_id="orig-turn")
        bot = store.append_message(group_id, "bot", "Bot", "短回复")
        self.plugin.sessions["original"] = {"id": "original"}
        self.plugin.select_group(group_id)
        main = self.render()["main_view"]
        history = self.open_history()
        self.click(find_ui(history, key=f"history-topic-{store.list_topics(group_id)[0]['id']}"), "history_open_topic", slot="command_tab")
        detail = self.render()["command_tab"]
        for root in (main, detail):
            user_card = find_ui(root, key=f"msg-{user['id']}")
            self.assertEqual((user_card["role"], find_ui(user_card, key="body")["kind"], user_card["copy_text"]),
                             ("user", "text", exact))
            self.assertNotIn("copy_text", find_ui(root, key=f"msg-{image_only['id']}"))
            for message in (member, bot):
                bubble = find_ui(root, key=f"msg-{message['id']}")
                self.assertEqual(bubble["copy_text"], message["content"])
                self.assertEqual(bubble["surface"], "elevated")
            member_card = find_ui(root, key=f"msg-{member['id']}")
            self.assertTrue(member_card["collapsed"])
            self.assertEqual(member_card["blocks"][0], {"kind": "turn_stream", "key": "stream",
                             "session_id": "original", "request_id": "orig-turn",
                             "include": ["process", "plan", "changed_files"]})
            member_card["blocks"].append({"kind": "custom", "node": {"kind": "badge", "label": "扩展"}})
            self.assertEqual(find_ui(member_card, label="扩展")["kind"], "badge")
            self.assertEqual(member_card["source_turn"], {"session_id": "original", "request_id": "orig-turn"})
            self.assertNotIn("process_groups", member_card)
            self.assertNotIn("changed_files", member_card)
            self.assertEqual(find_ui(find_ui(root, key=f"msg-{bot['id']}"), key="body")["kind"], "markdown")

        self.click(detail, "toggle_message", slot="command_tab")
        views = self.render()
        self.assertNotIn("main_view", views)
        detail = views["command_tab"]
        expanded = find_ui(detail, key=f"msg-{member['id']}")
        self.assertFalse(expanded["collapsed"])
        self.assertEqual(find_ui(expanded, key="body")["text"], "长回复" * 160)
        self.plugin.group_changed(group_id)
        main = self.render()["main_view"]
        self.assertTrue(find_ui(main, key=f"msg-{member['id']}")["collapsed"])
        self.click(main, "toggle_message")
        main = self.render()["main_view"]
        self.assertFalse(find_ui(main, key=f"msg-{member['id']}")["collapsed"])
        self.click(detail, "toggle_message", slot="command_tab")
        detail = self.render()["command_tab"]
        self.assertTrue(find_ui(detail, key=f"msg-{member['id']}")["collapsed"])
        self.plugin.group_changed(group_id)
        main = self.render()["main_view"]
        self.assertFalse(find_ui(main, key=f"msg-{member['id']}")["collapsed"])
        self.click(detail, "open_session", slot="command_tab")
        request, = self.frames()
        self.assertEqual(request["params"], {"view": "command", "session_id": "original"})

    def test_collaboration_cards_handoffs_and_waves(self):
        store = self.plugin.store
        group_id = store.create_group("发布群", "ws")["id"]
        lead = store.add_member(group_id, "规划者", "runner", is_lead=True)
        worker = store.add_member(group_id, "执行者", "runner", model="model")
        reviewer = store.add_member(group_id, "验收者", "runner")
        self.plugin.select_group(group_id)
        store.append_message(group_id, "member", "执行者", "上个话题的回执", sender_id=worker["id"])
        topic = self.plugin.orchestrator.start_new_topic(group_id)["topic_id"]
        self.plugin.select_group(group_id, topic)
        user = store.append_message(group_id, "user", "你", "开始发布")
        run = store.create_run(group_id, user["id"], "targeted", [])["id"]
        store.update_message(user["id"], relay_run_id=run)
        long_reply = "\n".join(f"第 {index} 行" for index in range(1, 13))
        dispatch = store.append_message(
            group_id, "member", "规划者", long_reply, sender_id=lead["id"], relay_run_id=run,
            reply_to_msg_id=user["id"], mentions=["执行者", "验收者"],
        )
        report = store.append_message(
            group_id, "member", "执行者", long_reply, sender_id=worker["id"], relay_run_id=run,
            reply_to_msg_id=dispatch["id"], thinking_level="high",
        )
        short = store.append_message(
            group_id, "member", "执行者", "短回执", sender_id=worker["id"], relay_run_id=run,
            reply_to_msg_id=dispatch["id"],
        )
        failure = "连接中断\n原始错误：EOF"
        failed = store.append_message(
            group_id, "member", "执行者", long_reply, sender_id=worker["id"], relay_run_id=run,
            reply_to_msg_id=dispatch["id"], status="failed", tool_hint=failure,
        )
        stream = store.append_message(
            group_id, "member", "验收者", long_reply, sender_id=reviewer["id"], relay_run_id=run,
            reply_to_msg_id=dispatch["id"], status="streaming",
        )
        note = store.append_message(group_id, "system", "群聊看门狗", "执行者：原会话断链。", relay_run_id=run)
        main = self.render()["main_view"]
        self.assertEqual(find_ui(main, key=f"msg-{note['id']}")["appearance"], "warning")
        wave = find_ui(main, key=f"relay-wave-{run}")
        self.assertTrue(find_ui(wave, kind="text", value="· 3 已完成", tone="muted"))
        self.assertTrue(find_ui(wave, kind="text", value="· 1 失败", tone="danger"))
        self.assertTrue(find_ui(wave, kind="badge", label="1 进行中"))
        flow = find_ui(main, key="chat_scroll")["items"]
        self.assertEqual(flow[flow.index(wave) + 1]["key"], f"msg-{user['id']}")
        self.assertFalse(any("directions" in item for item in walk_ui(main)))
        filters = self.open_roster()
        find_ui(find_ui(filters, key=f"select-member-{worker['id']}"), kind="dot", tone="danger")
        for row in (dispatch, short, failed, stream):
            self.assertEqual(find_ui(find_ui(main, key=f"msg-{row['id']}"), key="body")["text"], row["content"])
        failed_card = find_ui(main, key=f"msg-{failed['id']}")
        self.assertEqual((failed_card["appearance"], find_ui(failed_card, kind="status")["detail"]), ("danger", failure))

        card = find_ui(main, key=f"msg-{report['id']}")
        self.assertEqual((card["appearance"], card["collapsed"]), ("compact", True))
        self.assertEqual(card["sender"]["subtitle"], "high · 已完成")
        for message, tone, role in [(dispatch, "accent", "Lead"), (report, "info", "执行"),
                                    (stream, "success", "验收")]:
            bubble = find_ui(main, key=f"msg-{message['id']}")
            self.assertEqual(bubble["card_tint"], "avatar")
            self.assertEqual((bubble["card_tone"], bubble["sender"]["avatar_tone"]), (tone, tone))
            self.assertIn({"label": role, "tone": tone}, bubble["sender"]["badges"])
            self.assertTrue(bubble["sender"]["icon"])
        self.assertNotIn("card_tint", failed_card)
        self.assertEqual(failed_card["card_tone"], "danger")
        for bubble in (node for node in flow if node["kind"] == "chat_message"):
            self.assertEqual(bubble["actions_visibility"], "hover")
        self.assertNotIn("第 12 行", card["collapsed_preview"])
        self.assertNotIn("content", card)
        self.click(card, "toggle_message")
        main = self.render()["main_view"]
        card = find_ui(main, key=f"msg-{report['id']}")
        self.assertTrue(find_ui(card, text=long_reply))

        store.update_message(stream["id"], content=long_reply + "\n继续核对")
        self.plugin.message_changed(group_id, stream["id"])
        self.plugin.flush_render()
        patch, = self.frames()
        self.assertEqual(patch["params"]["key"], f"msg-{stream['id']}")
        self.reply(patch, {})
        self.plugin.group_changed(group_id)
        main = self.render()["main_view"]
        self.assertTrue(find_ui(find_ui(main, key=f"msg-{report['id']}"), label="收起"))
        self.click(find_ui(main, key=f"msg-{report['id']}"), "toggle_message")
        main = self.render()["main_view"]
        self.assertTrue(find_ui(main, key=f"msg-{report['id']}")["collapsed"])

    def test_follow_up_buttons_ignore_canvas_focus(self):
        store = self.plugin.store
        group_id = store.create_group("发布群", "ws")["id"]
        lead = store.add_member(group_id, "规划者", "runner", is_lead=True)
        worker = store.add_member(group_id, "执行者", "runner")
        store.update_member(lead["id"], session_id="lead")
        store.update_member(worker["id"], session_id="worker")
        self.plugin.sessions.update({"lead": {"status": "running"}, "worker": {"status": "idle"}})
        historical = store.append_message(group_id, "member", "规划者", "旧回复", sender_id=lead["id"])
        self.plugin.select_group(group_id)
        main = self.render()["main_view"]
        self.assertEqual(find_ui(main, key="composer-send")["payload"]["delivery_mode"], "steer")
        self.click(find_ui(self.open_roster(), key=f"select-member-{worker['id']}"), "select_member", slot="popover")
        self.assertNotIn("main_view", self.render())

        self.action("reply", group_id=group_id, msg_id=historical["id"])
        self.plugin.handle_frame({"event": "settings.updated", "params": {"settings": {"follow_up_mode": "queue"}}})
        quoted = self.render()["main_view"]
        self.assertIn("回复 规划者", find_ui(quoted, key=ui.COMPOSER_KEY)["placeholder"])
        for key, mode, label in (("composer-send", "queue", "排队"), ("composer-send-alternate", "steer", "插话")):
            button = find_ui(quoted, key=key)
            self.assertEqual((button["label"], button["payload"]["delivery_mode"]), (label, mode))
            self.assertEqual(button["include_input_keys"], [ui.COMPOSER_KEY])
            self.assertIn(label, button["tooltip"])
        self.click(find_ui(quoted, key="composer-send"), "send", inputs={ui.COMPOSER_KEY: "等本轮结束后补充"})
        submitted, = self.frames()
        self.assertEqual((submitted["method"], submitted["params"]["session_id"], submitted["params"]["mode"]),
                         ("core.submit_follow_up", "lead", "queue"))
        self.reply(submitted, {"outcome": "queued", "queued_id": "q-ui"})
        queued = self.render()["main_view"]
        row, = find_ui(queued, kind="chat_composer")["queue"]["items"]
        self.assertEqual((row["target"], row["preview"]), ("规划者", "等本轮结束后补充"))
        self.action(row["remove_action_id"], **row["remove_payload"])
        removal, = self.frames()
        self.assertEqual((removal["method"], removal["params"]), (
            "core.remove_queued", {"session_id": "lead", "queued_id": "q-ui"},
        ))
        self.reply(removal, {"removed": True})
        refreshed = self.render()["main_view"]
        self.assertNotIn("queue", find_ui(refreshed, kind="chat_composer"))

        self.action("reply", group_id=group_id, msg_id=historical["id"])
        alternate = find_ui(self.render()["main_view"], key="composer-send-alternate")
        self.click(alternate, "send", inputs={ui.COMPOSER_KEY: "现在修正方向"})
        submitted, = self.frames()
        self.assertEqual((submitted["method"], submitted["params"]["session_id"], submitted["params"]["mode"]),
                         ("core.submit_follow_up", "lead", "steer"))

    def test_composer_declares_only_initial_restored_and_cleared_values(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        self.plugin.select_group(group_id)
        first_topic = self.plugin.topic_id

        def composer():
            return find_ui(self.render()["main_view"], key=ui.COMPOSER_KEY)

        first = composer()
        self.action(first["action_id"], value="话题一的草稿")
        self.plugin.group_changed(group_id)
        self.assertEqual(composer(), first)

        second_topic = store.create_topic(group_id)["id"]
        self.plugin.select_group(group_id, second_topic)
        second = composer()
        self.assertEqual((second["value"], second["revision"]), ("", first["revision"] + 1))
        self.action(second["action_id"], value="话题二的草稿")

        self.plugin.select_group(group_id, first_topic)
        restored = composer()
        self.assertEqual((restored["value"], restored["revision"]),
                         ("话题一的草稿", second["revision"] + 1))
        self.action(restored["action_id"], value="话题一的草稿，补充说明")
        self.plugin.group_changed(group_id)
        self.assertEqual(composer(), restored)

        self.action(restored["action_id"], trigger="submit", value="话题一的草稿，补充说明")
        cleared = composer()
        self.assertEqual((cleared["value"], cleared["revision"]), ("", restored["revision"] + 1))
        message, = store.list_messages(group_id, topic_id=first_topic)
        self.assertEqual(message["content"], "话题一的草稿，补充说明")
        self.plugin.select_group(group_id, second_topic)
        self.assertEqual(composer()["value"], "话题二的草稿")
        self.plugin.select_group(group_id, first_topic)
        self.assertEqual(composer()["value"], "")

    def test_background_group_unread_updates_sidebar_and_rail(self):
        store = self.plugin.store
        current = store.create_group("当前群", "ws")
        background = store.create_group("后台群", "ws")
        self.plugin.select_group(current["id"])
        self.render()

        self.plugin.received(background["id"], background["topic_id"])
        self.plugin.flush_render()
        badge, sidebar = self.frames()
        self.assertEqual((badge["method"], badge["params"]),
                         ("ui.set_badge", {"target": "rail", "count": 1, "dot": False}))
        self.assertEqual((sidebar["method"], sidebar["params"]["slot"]), ("ui.render", "left_sidebar"))
        row = find_ui(sidebar["params"]["root"], key=f"group-{background['id']}")
        self.assertEqual(find_ui(row, kind="badge")["label"], "1")

    def test_composer_draft_mentions_patch_only_when_button_shape_changes(self):
        store = self.plugin.store
        group_id = store.create_group("发布群", "ws")["id"]
        lead = store.add_member(group_id, "规划者", "runner", is_lead=True)
        worker = store.add_member(group_id, "开发", "runner", max_concurrency=2)
        store.update_member(lead["id"], session_id="lead")
        instance = store.get_or_create_instance(worker["id"], 1)
        store.update_instance(instance["id"], session_id="slot-1")
        self.plugin.sessions.update({"lead": {"status": "idle"}, "slot-1": {"status": "running"}})
        self.plugin.select_group(group_id)
        main = self.render()["main_view"]
        composer = find_ui(main, key=ui.COMPOSER_KEY)
        draft_action = composer["action_id"]
        self.assertTrue(composer["emit_on_change"])
        self.assertEqual(find_ui(main, key="composer-send")["label"], "发送")

        for value, label in (
            ("@开发 先看", None),
            ("@开发 第一项\n@开发 第二项", "插话"),
            ("@开发 第一项\n@开发 第二项补充说明", None),
            ("@开发 仍然只查一项", "发送"),
            ("@开发-1 先看", "插话"),
            ("@开发-1 先看看", None),
            ("@all 汇报", None),
            ("@规划者 先看", "发送"),
            ("@开发 继续", None),
        ):
            with self.subTest(value=value):
                self.action(draft_action, value=value)
                self.plugin.flush_render()
                frames = self.frames()
                if label:
                    patch_request, = frames
                    self.assertEqual((patch_request["method"], patch_request["params"]["key"]),
                                     ("ui.render_patch", "composer-actions"))
                    self.assertEqual(find_ui(patch_request["params"]["node"], key="composer-send")["label"], label)
                    self.reply(patch_request, {})
                else:
                    self.assertEqual(frames, [])
                self.assertEqual(self.plugin.composer_draft, value)
        self.assertEqual(store.list_messages(group_id), [])
        self.action(draft_action, trigger="submit", value="@开发 真正提交")
        created, = self.frames()
        self.assertEqual(created["method"], "core.create_session")
        self.assertIsNotNone(store.get_execution(worker["id"], 2))
        self.assertEqual(self.plugin.composer_draft, "")
        self.action(draft_action, value="待清空")
        self.plugin.select_group(group_id, store.create_topic(group_id)["id"])
        self.assertEqual(self.plugin.composer_draft, "")
        self.action(draft_action, value="离开群聊")
        self.plugin.select_group(store.create_group("另一个群", "ws")["id"])
        self.assertEqual(self.plugin.composer_draft, "")

    def test_paused_host_queue_reconciles_external_remove_and_can_resume_or_send(self):
        store = self.plugin.store
        group_id = store.create_group("发布群", "ws")["id"]
        member = store.add_member(group_id, "开发", "runner")
        sid = "worker"
        store.update_member(member["id"], session_id=sid)
        self.plugin.sessions[sid] = {"id": sid, "status": "idle", "thinking_level": "high"}
        self.plugin.select_group(group_id)
        self.action("send", value="@开发 开始")
        sent, = self.frames()
        self.reply(sent, {"request_id": "active"})
        self.expect_notification_sync()

        def session_status(status):
            self.plugin.handle_frame({"event": "core.session_updated", "params": {
                "session": {"id": sid, "status": status, "thinking_level": "high"},
            }})

        def session_event(request_id, event_type, **data):
            self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
                "session_id": sid, "request_id": request_id, "kind": {"type": event_type, **data},
            }}})

        def queue_snapshot(*items):
            self.plugin.handle_frame({"event": "core.queue_updated", "params": {
                "session_id": sid, "queued": list(items),
            }})

        session_status("running")
        queued = []
        for index in range(2):
            queue_id = f"q-{index}"
            self.action("send", value=f"@开发 任务 {index}", delivery_mode="queue")
            request, = self.frames()
            self.reply(request, {"outcome": "queued", "queued_id": queue_id})
            queued.append({"id": queue_id, "sender": request["params"]["sender"]})
        # 前一轮快照可能晚于第二条 RPC 回执，不能取消尚未出现在快照里的消息。
        queue_snapshot(queued[0])
        self.assertEqual(len(self.plugin.orchestrator.queued_for_member(group_id, member["id"])), 2)
        queue_snapshot(*queued)
        removed = next(turn for turn in self.plugin.orchestrator.follow_ups.values() if turn.request_id == "q-0")
        queue_snapshot(queued[1])
        self.assertEqual(store.get_message(removed.message_id)["status"], "cancelled")
        self.assertEqual(len(self.plugin.orchestrator.queued_for_member(group_id, member["id"])), 1)

        session_event("active", "failed", message="执行异常")
        session_status("failed")
        self.frames()
        rows = find_ui(self.render()["main_view"], kind="chat_composer")["queue"]["items"]
        self.assertTrue(any(row.get("paused_hint") == "队列已暂停" for row in rows))
        self.assertTrue(any(row["remove_action_id"] == "cancel_queued" for row in rows))

        self.action("send", value="@开发 继续调查")
        sent, = self.frames()
        self.assertEqual(sent["method"], "core.send_prompt")
        self.reply(sent, {"request_id": "new"})
        session_status("running")
        rows = find_ui(self.render()["main_view"], kind="chat_composer")["queue"]["items"]
        self.assertFalse(any("resume" in row for row in rows))
        session_event("new", "cancelled")
        session_status("cancelled")
        rows = find_ui(self.render()["main_view"], kind="chat_composer")["queue"]["items"]
        resume_action = next(row["resume"] for row in rows if "resume" in row)
        self.action(resume_action["action_id"], **resume_action["payload"])
        resume, = self.frames()
        self.assertEqual((resume["method"], resume["params"]), ("core.resume_queue", {"session_id": sid}))
        session_event("q-1", "prompt", sender=queued[1]["sender"])
        queue_snapshot()
        self.reply(resume, {"request_id": "q-1"})
        active = self.plugin.orchestrator.turns[(self.plugin.topic_id, member["id"])]
        self.assertEqual((active.request_id, active.started), ("q-1", True))
        self.assertNotIn("queue", find_ui(self.render()["main_view"], kind="chat_composer"))

    def test_host_leftover_queue_pauses_after_cancelled_steer_or_persistence_failure(self):
        for terminal in ("cancelled", "idle", "persistence_failed"):
            with self.subTest(terminal=terminal):
                store = self.plugin.store
                group_id = store.create_group(terminal, "ws")["id"]
                member = store.add_member(group_id, "开发", "runner")
                sid = f"session-{terminal}"
                session = {"id": sid, "status": "idle", "thinking_level": "high"}
                store.update_member(member["id"], session_id=sid)
                self.plugin.sessions[sid] = session
                self.plugin.select_group(group_id)
                self.action("send", value="@开发 开始")
                sent, = self.frames()
                self.reply(sent, {"request_id": "active"})
                self.expect_notification_sync()
                relay = self.plugin.orchestrator
                active = relay.turns[(self.plugin.topic_id, member["id"])]
                self.plugin.handle_frame({"event": "core.session_updated", "params": {
                    "session": {**session, "status": "running"},
                }})
                self.action("send", value="@开发 补充", delivery_mode="steer")
                follow_up, = self.frames()
                self.assertEqual(follow_up["method"], "core.submit_follow_up")
                self.reply(follow_up, {"outcome": "steered", "request_id": "active"})
                self.plugin.handle_frame({"event": "core.queue_updated", "params": {
                    "session_id": sid, "queued": [{"id": "leftover", "sender": follow_up["params"]["sender"]}],
                }})
                if terminal != "persistence_failed":
                    # 原会话先停止后才收到插话，旧轮取消且内核没有启动队首。
                    self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
                        "session_id": sid, "request_id": "active", "kind": {"type": "cancelled"},
                    }}})
                    self.assertIsNot(relay.turns.get(member["id"]), active)
                    self.plugin.handle_frame({"event": "core.session_updated", "params": {
                        "session": {**session, "status": terminal},
                    }})
                else:
                    self.plugin.handle_frame({"event": "core.request_persistence_failed", "params": {
                        "session_id": sid, "request_id": "active", "message": "无法保存轮次",
                    }})
                    message = store.get_message(active.message_id)
                    self.assertEqual((message["status"], message["tool_hint"]), ("failed", "无法保存轮次"))
                    self.assertIsNot(relay.turns.get(member["id"]), active)
                    self.frames()

                rows = find_ui(self.render()["main_view"], kind="chat_composer")["queue"]["items"]
                self.assertTrue(any(row.get("paused_hint") == "队列已暂停" for row in rows))
                self.assertTrue(any(row.get("resume", {}).get("action_id") == "resume_queue" for row in rows))
                self.assertTrue(any(row["remove_action_id"] == "cancel_queued" for row in rows))
                self.action("send", value="@开发 开启新轮")
                fresh, = self.frames()
                self.assertEqual(fresh["method"], "core.send_prompt")
                self.reply(fresh, {"request_id": f"fresh-{terminal}"})
                self.plugin.handle_frame({"event": "core.session_updated", "params": {
                    "session": {**session, "status": "running"},
                }})
                rows = find_ui(self.render()["main_view"], kind="chat_composer")["queue"]["items"]
                self.assertFalse(any("resume" in row for row in rows))
                self.assertTrue(any(row["remove_action_id"] == "cancel_queued" for row in rows))

    def test_mcp_post_waits_for_all_create_and_send_results_and_expires_once(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        idle = store.add_member(group_id, "已有", "runner")
        store.add_member(group_id, "新成员", "runner")
        store.update_member(idle["id"], session_id="idle")
        self.plugin.sessions["idle"] = {"id": "idle", "status": "idle", "thinking_level": "high"}
        self.plugin.clock = lambda: clock
        clock = self.plugin.orchestrator._observed_at

        def post(request_id, content):
            self.plugin.handle_frame({"id": request_id, "method": "mcp.call_tool", "params": {
                "tool_name": "post_group_message", "caller": "bot", "arguments": {
                    "group_id": group_id, "content": content,
                },
            }})
            return self.frames()

        requests = post("aggregate", "@已有 先查\n@新成员 再查")
        self.assertEqual({frame["method"] for frame in requests}, {"core.send_prompt", "core.create_session"})
        send = next(frame for frame in requests if frame["method"] == "core.send_prompt")
        create = next(frame for frame in requests if frame["method"] == "core.create_session")
        self.reply(create, {"id": "fresh"})
        created = self.frames()
        fresh = next(frame for frame in created if frame.get("method") == "core.send_prompt")
        self.assertFalse(any(frame.get("id") == "aggregate" for frame in created))
        self.reply(send, {"request_id": "active"})
        route, = self.expect_notification_sync()
        self.assertEqual(route["request_id"], "active")
        self.plugin.handle_frame({"id": fresh["id"], "ok": False, "error": {"message": "执行器不可用"}})
        response = next(frame for frame in self.frames() if frame.get("id") == "aggregate")
        dispatches = response["result"]["structured_content"]["dispatches"]
        self.assertEqual([(item["target"], item["delivery"]) for item in dispatches],
                         [("已有", "started"), ("新成员", "failed")])
        self.assertEqual(dispatches[1]["error"], "执行器不可用")

        store.add_member(group_id, "拒绝", "runner")
        rejected, = post("create-error", "@拒绝 检查")
        self.plugin.handle_frame({"id": rejected["id"], "ok": False, "error": {"message": "工作区不可用"}})
        reply = next(frame for frame in self.frames() if frame.get("id") == "create-error")
        dispatch, = reply["result"]["structured_content"]["dispatches"]
        self.assertEqual((dispatch["delivery"], dispatch["error"]), ("failed", "工作区不可用"))

        timeout_member = store.add_member(group_id, "超时", "runner")
        hanging, = post("timeout", "@超时 检查")
        self.assertEqual(hanging["method"], "core.create_session")
        timed_out = self.plugin.orchestrator.turns[(timeout_member["topic_id"], timeout_member["id"])]
        deadline = self.plugin.orchestrator.next_dispatch_deadline()
        self.assertEqual(deadline, clock + 20)
        clock = deadline
        self.plugin.poll_watchdog()
        reply = next(frame for frame in self.frames() if frame.get("id") == "timeout")
        dispatch, = reply["result"]["structured_content"]["dispatches"]
        self.assertEqual((dispatch["delivery"], dispatch["error"]), ("failed", "等待宿主确认分派超时"))
        message = store.get_message(timed_out.message_id)
        self.assertEqual((message["status"], message["tool_hint"]), ("failed", dispatch["error"]))
        self.assertNotIn(timed_out.key, self.plugin.orchestrator.turns)
        self.assertIsNone(self.plugin.orchestrator.next_dispatch_deadline())
        retried, = post("retry", "@超时 重试")
        self.assertEqual(retried["method"], "core.create_session")
        self.reply(retried, {"id": "recovered-session"})
        sent = next(frame for frame in self.frames() if frame.get("method") == "core.send_prompt")
        self.reply(hanging, {"id": "late-session"})
        self.assertEqual(self.frames(), [])
        self.assertEqual(store.get_member(timeout_member["id"])["session_id"], "recovered-session")
        self.reply(sent, {"request_id": "recovered-request"})
        routes, reply = self.frames()
        self.assertEqual(routes["method"], "ui.set_session_notifications")
        self.assertEqual((reply["id"], reply["result"]["structured_content"]["dispatches"][0]["delivery"]),
                         ("retry", "started"))

    def test_mcp_prompt_confirms_new_turn_and_native_steer_before_rpc_reply(self):
        store = self.plugin.store
        group_id = store.create_group("研发", "ws")["id"]
        member = store.add_member(group_id, "执行者", "runner")
        session_id = "member-session"
        request_id = "active-request"
        store.update_member(member["id"], session_id=session_id)
        self.plugin.sessions[session_id] = {"id": session_id, "status": "idle", "thinking_level": "high"}
        clock = self.plugin.clock()
        self.plugin.clock = lambda: clock
        relay = self.plugin.orchestrator

        for call_id, mode, method, delivery, rpc_result in (
            ("start", "queue", "core.send_prompt", "started", {"request_id": request_id}),
            ("steer", "steer", "core.submit_follow_up", "steered", {"outcome": "steered", "request_id": request_id}),
        ):
            with self.subTest(call_id=call_id):
                self.plugin.handle_frame({"id": call_id, "method": "mcp.call_tool", "params": {
                    "tool_name": "post_group_message", "caller": "bot", "arguments": {
                        "group_id": group_id, "content": "@执行者 执行", "delivery_mode": mode,
                    },
                }})
                submitted, = self.frames()
                self.assertEqual(submitted["method"], method)
                deadline = relay.next_dispatch_deadline()
                self.assertEqual(deadline, clock + 20)
                clock += 19
                self.plugin.handle_frame({"event": "core.session_event", "params": {"event": {
                    "session_id": session_id, "request_id": request_id,
                    "kind": {"type": "prompt", "sender": submitted["params"]["sender"]},
                }}})
                frames = self.frames()
                if call_id == "start":
                    self.assertEqual(frames.pop(0)["method"], "ui.set_session_notifications")
                reply, = frames
                dispatch, = reply["result"]["structured_content"]["dispatches"]
                self.assertEqual((reply["id"], dispatch["delivery"]), (call_id, delivery))
                self.assertIsNone(relay.next_dispatch_deadline())
                turn = relay.turns[(member["topic_id"], member["id"])]
                self.assertEqual(turn.request_id, request_id)
                self.assertEqual(relay._group_requests[session_id], (group_id, request_id))
                clock = deadline + 1
                self.plugin.poll_watchdog()
                self.reply(submitted, rpc_result)
                self.assertEqual(self.frames(), [])
                self.assertIs(relay.turns[turn.key], turn)
                self.assertEqual(store.get_message(turn.message_id)["status"], "streaming")

        self.assertEqual(len(store.list_streaming_messages(group_id)), 1)

    def test_host_queue_previews_and_cancels_an_original_session_item(self):
        store = self.plugin.store
        group_id = store.create_group("发布群", "ws")["id"]
        member = store.add_member(group_id, "规划者", "runner", is_lead=True)
        store.update_member(member["id"], session_id="lead")
        self.plugin.select_group(group_id)
        self.plugin.handle_frame({"event": "core.queue_updated", "params": {
            "session_id": "lead", "queued": [{
                "id": "host-only", "session_id": "lead", "sender": "local",
                "text": "从原会话补查回滚结果", "images": [PNG],
            }],
        }})
        root = self.render()["main_view"]
        row, = find_ui(root, kind="chat_composer")["queue"]["items"]
        self.assertEqual((row["preview"], row["image_count"]), ("从原会话补查回滚结果", 1))
        self.action(row["remove_action_id"], **row["remove_payload"])
        removal, = self.frames()
        self.assertEqual((removal["method"], removal["params"]), (
            "core.remove_queued", {"session_id": "lead", "queued_id": "host-only"},
        ))

    def test_rail_badge_and_historical_model(self):
        group_id = self.plugin.store.create_group("研发", "ws")["id"]
        member = self.plugin.store.add_member(group_id, "审查", "runner", model="current")
        self.plugin.sessions["original"] = {"model": "original-model"}
        message = self.plugin.store.append_message(
            group_id, "member", "审查", "旧会话回复", sender_id=member["id"], session_id="original",
        )
        self.plugin.set_visible(False)
        self.plugin.received(group_id, message["topic_id"])
        self.plugin.flush_render()
        frames = self.frames()
        badge = next(frame for frame in frames if frame.get("method") == "ui.set_badge")
        self.assertEqual(badge["params"]["count"], 1)
        for frame in frames:
            self.reply(frame, {})
        self.plugin.select_group(group_id)
        self.slot_visible("main_view", True)
        main = self.render()["main_view"]
        card = next(node for node in walk_ui(main) if node.get("key") == f"msg-{message['id']}")
        self.assertIn("original-model", json.dumps(card, ensure_ascii=False))
        original = next(node for node in walk_ui(card) if node.get("action_id") == "open_session")
        self.assertEqual(original["payload"]["session_id"], "original")
        self.assertEqual(self.plugin.store.get_group(group_id)["unread_count"], 0)

    def test_process_emits_only_ndjson_and_shuts_down(self):
        with tempfile.TemporaryDirectory() as directory:
            init = {**self.initial_frame, "params": {**self.initial_frame["params"], "data_dir": directory}}
            started = subprocess.run(
                [sys.executable, str(Path(__file__).resolve().parents[1] / "main.py")],
                input=json.dumps(init) + '\n{"event":"host.shutdown","params":{}}\n',
                capture_output=True, text=True, timeout=5, check=True,
            )
            self.assertTrue((Path(directory) / "groups.db").exists())
        frames = [json.loads(line) for line in started.stdout.splitlines()]
        self.assertEqual(started.stderr, "")
        self.assertEqual({frame["params"]["slot"] for frame in frames if frame.get("method") == "ui.render"},
                         {"left_sidebar", "main_header", "header_tools", "main_view"})


def _assert_matches_object_schema(testcase, data, schema):
    testcase.assertEqual(schema["type"], "object")
    testcase.assertIsInstance(data, dict)
    required = set(schema.get("required", ()))
    props = schema.get("properties", {})
    testcase.assertTrue(required <= data.keys(), f"missing required keys: {required - data.keys()}")
    if schema.get("additionalProperties") is False:
        testcase.assertTrue(data.keys() <= props.keys(), f"unexpected keys: {data.keys() - props.keys()}")
    for key, value in data.items():
        field_schema = props[key]
        if "enum" in field_schema:
            testcase.assertIn(value, field_schema["enum"])
        expected_type = field_schema.get("type")
        if expected_type == "string":
            testcase.assertIsInstance(value, str)
            if "minLength" in field_schema:
                testcase.assertGreaterEqual(len(value), field_schema["minLength"])
            if "maxLength" in field_schema:
                testcase.assertLessEqual(len(value), field_schema["maxLength"])
        elif expected_type == "boolean":
            testcase.assertIsInstance(value, bool)
        elif expected_type == "array":
            testcase.assertIsInstance(value, list)
            if "minItems" in field_schema:
                testcase.assertGreaterEqual(len(value), field_schema["minItems"])
            if "maxItems" in field_schema:
                testcase.assertLessEqual(len(value), field_schema["maxItems"])
            item_schema = field_schema.get("items", {})
            for item in value:
                if "oneOf" in item_schema:
                    matched = False
                    for branch in item_schema["oneOf"]:
                        if branch.get("type") == "string" and isinstance(item, str):
                            matched = True
                            break
                        if branch.get("type") == "object" and isinstance(item, dict):
                            _assert_matches_object_schema(testcase, item, branch)
                            matched = True
                            break
                    testcase.assertTrue(matched, f"array item {item!r} did not match oneOf")
                elif item_schema.get("type") == "object":
                    _assert_matches_object_schema(testcase, item, item_schema)
                elif item_schema.get("type") == "string":
                    testcase.assertIsInstance(item, str)


class DecisionAndEventTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.output = io.StringIO()
        self.now = 100.0
        self.plugin = AgentGroupPlugin(self.output, lambda: self.now)
        self.plugin.handle_frame({
            "event": "host.init",
            "params": {
                "protocol_version": 3,
                "data_dir": self.directory.name,
                "settings": {},
                "app": {"active_view": "plugin:agent-group"},
                "snapshot": {
                    "sessions": [
                        {"id": "lead-s", "title": "Lead", "status": "idle", "workspace_id": "ws"},
                        {"id": "dev-s", "title": "Dev", "status": "idle", "workspace_id": "ws"},
                    ],
                    "workspaces": [{"id": "ws", "name": "工作区"}],
                    "runners": [{"id": "runner", "display_name": "Runner", "available": True,
                                 "detected_models": ["model-a"], "default_model": "model-a"}],
                },
            },
        })
        self.addCleanup(self.plugin.store.close)
        init_frames = self.frames()
        bots_req = next(f for f in init_frames if f["method"] == "bots.list")
        self.pending_control_reqs = {
            f["method"]: f for f in init_frames
            if f["method"] in ("core.list_pending_approvals", "core.list_pending_questions")
        }
        self.plugin.handle_frame({"id": bots_req["id"], "ok": True,
                                  "result": {"bots": [{"id": "dot", "display_name": "Dot"}]}})
        self.startup_frames = self.frames()

    def frames(self):
        lines = self.output.getvalue().splitlines()
        self.output.seek(0)
        self.output.truncate()
        return [json.loads(line) for line in lines]

    def emitted_events(self, name=None):
        events = [f["params"] for f in self.frames() if f.get("method") == "mcp.emit_event"]
        if name is not None:
            return [e for e in events if e["name"] == name]
        return events

    def call_tool(self, tool, *, caller="dev-s", caller_target="runners", async_reply=False, **arguments):
        if async_reply:
            self.plugin.handle_frame({
                "id": f"call-{tool}",
                "method": "mcp.call_tool",
                "params": {
                    "tool_name": tool, "arguments": arguments,
                    "caller": caller, "caller_target": caller_target,
                },
            })
            return self.frames()
        return mcp.call_tool(self.plugin, {
            "tool_name": tool, "arguments": arguments,
            "caller": caller, "caller_target": caller_target,
        })

    def _setup_group(self, *, with_lead=True):
        store = self.plugin.store
        group = store.create_group("方案评审", "ws")
        lead = store.add_member(group["id"], "规划者", "runner", is_lead=with_lead)
        dev = store.add_member(group["id"], "执行者", "runner")
        store.update_member(lead["id"], session_id="lead-s")
        store.update_member(dev["id"], session_id="dev-s")
        return group, lead, dev

    def test_events_registered_and_schemas_strict(self):
        tools_frame, events_frame = self.startup_frames[0], self.startup_frames[1]
        self.assertEqual(tools_frame["method"], "mcp.register_tools")
        self.assertEqual(events_frame["method"], "mcp.register_events")
        events = {event["name"]: event for event in events_frame["params"]["events"]}
        self.assertEqual(set(events), {"control_required", "decision_required"})
        for event in events.values():
            self.assertEqual(event["targets"], ["bots"])
            self.assertEqual(event["input_schema"]["type"], "object")
            self.assertIs(event["input_schema"]["additionalProperties"], False)
            self.assertEqual(event["payload_schema"]["type"], "object")
            self.assertIs(event["payload_schema"]["additionalProperties"], False)
            self.assertTrue(event["description"].strip())
        self.assertEqual(
            set(events["control_required"]["payload_schema"]["properties"]),
            {
                "group_id", "group_name", "topic_id", "topic_title",
                "control_type", "control_id", "session_id", "member_id",
                "member_name", "title", "summary", "options",
            },
        )
        self.assertEqual(
            set(events["decision_required"]["payload_schema"]["properties"]),
            {
                "decision_id", "group_id", "group_name", "topic_id", "topic_title",
                "requester_name", "title", "summary", "options", "allow_freeform",
            },
        )
        long_bad = "bad id/with spaces!" + "x" * 150
        sanitized = mcp.sanitize_event_id(long_bad)
        self.assertRegex(sanitized, r"^[A-Za-z0-9._:-]{1,128}$")

    def test_control_required_baseline_dedup_and_clear_reemit(self):
        group, _, _ = self._setup_group()
        events_schema = {e["name"]: e["payload_schema"] for e in mcp.EVENTS}
        event_id_re = re.compile(r"^[A-Za-z0-9._:-]{1,128}$")

        # 1) 冷启动初始快照回放：只建立基线，不发射事件。
        approval_1 = {
            "approval_id": "apr-1", "session_id": "dev-s", "request_id": "req-1",
            "title": "写文件审批" + "长" * 250, "detail": "详细路径" + "细" * 600,
            "options": [{"id": "allow", "label": "允许", "allow": True},
                        {"id": "deny", "label": "拒绝", "allow": False}],
        }
        question_1 = {
            "question_id": "q-1", "session_id": "dev-s", "request_id": "req-1",
            "message": "请选择目标环境",
            "questions": [
                {"id": "env", "prompt": "环境", "options": [{"value": "prod", "label": "生产"}]},
                {"id": "mode", "prompt": "模式", "options": [{"value": "fast", "label": "快速"}]},
            ],
        }
        self.plugin.handle_frame({
            "id": self.pending_control_reqs["core.list_pending_approvals"]["id"],
            "ok": True, "result": {"dev-s": approval_1},
        })
        self.plugin.handle_frame({
            "id": self.pending_control_reqs["core.list_pending_questions"]["id"],
            "ok": True, "result": {"dev-s": question_1},
        })
        self.assertEqual(self.emitted_events("control_required"), [])
        self.assertIn("dev-s", self.plugin.orchestrator.approvals)
        self.assertIn("dev-s", self.plugin.orchestrator.questions)

        # 2) 实时收到同一 approval_id / question_id：去重不重发。
        self.plugin.handle_frame({"event": "core.approval_updated",
                                  "params": {"session_id": "dev-s", "approval": approval_1}})
        self.plugin.handle_frame({"event": "core.question_updated",
                                  "params": {"session_id": "dev-s", "question": question_1}})
        self.assertEqual(self.emitted_events("control_required"), [])

        # 3) 清除后新 ID 正常发射，且长文案被安全截断、字段严格符合 Schema。
        self.plugin.handle_frame({"event": "core.approval_updated",
                                  "params": {"session_id": "dev-s", "approval": None}})
        approval_2 = {**approval_1, "approval_id": "apr-2"}
        self.plugin.handle_frame({"event": "core.approval_updated",
                                  "params": {"session_id": "dev-s", "approval": approval_2}})
        emitted = self.emitted_events("control_required")
        self.assertEqual(len(emitted), 1)
        event = emitted[0]
        self.assertRegex(event["event_id"], event_id_re)
        _assert_matches_object_schema(self, event["data"], events_schema["control_required"])
        self.assertEqual(event["data"]["group_id"], group["id"])
        self.assertEqual(event["data"]["control_type"], "approval")
        self.assertEqual(event["data"]["control_id"], "apr-2")
        self.assertEqual(event["data"]["member_name"], "执行者")
        self.assertLessEqual(len(event["data"]["title"]), 200)
        self.assertLessEqual(len(event["data"]["summary"]), 500)
        self.assertEqual(event["data"]["options"], [{"id": "allow", "label": "允许"},
                                                    {"id": "deny", "label": "拒绝"}])

        # 4) 直接更换 question_id 也正常发射（无需先发 None）。
        question_2 = {
            "question_id": "q-2", "session_id": "dev-s", "request_id": "req-2",
            "questions": [{"id": "env", "prompt": "部署到哪里？",
                           "options": [{"value": "staging", "label": "预发"}]}],
        }
        self.plugin.handle_frame({"event": "core.question_updated",
                                  "params": {"session_id": "dev-s", "question": question_2}})
        q_emitted = self.emitted_events("control_required")
        self.assertEqual(len(q_emitted), 1)
        _assert_matches_object_schema(self, q_emitted[0]["data"], events_schema["control_required"])
        self.assertEqual(q_emitted[0]["data"]["control_type"], "question")
        self.assertEqual(q_emitted[0]["data"]["control_id"], "q-2")
        self.assertEqual(q_emitted[0]["data"]["options"], [{"id": "staging", "label": "预发"}])

        # 5) 重复发送 q-2 仍去重。
        self.plugin.handle_frame({"event": "core.question_updated",
                                  "params": {"session_id": "dev-s", "question": question_2}})
        self.assertEqual(self.emitted_events("control_required"), [])

    def test_request_user_decision_idempotency_and_pending_limit(self):
        group, _, _ = self._setup_group()
        gid, tid = group["id"], group["topic_id"]
        options = [
            {"id": "a", "label": "方案 A", "description": "改动小", "recommended": True},
            {"id": "b", "label": "方案 B"},
        ]
        # 首次创建并发射 decision_required，不产生群聊消息。
        first = self.call_tool(
            "request_user_decision",
            group_id=gid, topic_id=tid, idempotency_key="arch-choice-1",
            title="选择事件方案", summary="A 更轻，B 更通用", options=options,
        )["structured_content"]
        self.assertEqual(first["status"], "pending")
        self.assertTrue(first["emitted"])
        events = self.emitted_events("decision_required")
        self.assertEqual(len(events), 1)
        self.assertRegex(events[0]["event_id"], r"^[A-Za-z0-9._:-]{1,128}$")
        schema = {e["name"]: e["payload_schema"] for e in mcp.EVENTS}["decision_required"]
        _assert_matches_object_schema(self, events[0]["data"], schema)
        self.assertEqual(events[0]["data"]["decision_id"], first["decision_id"])
        self.assertEqual(events[0]["data"]["requester_name"], "执行者")
        self.assertEqual(events[0]["data"]["options"][1],
                         {"id": "b", "label": "方案 B", "description": "", "recommended": False})
        self.assertTrue(events[0]["data"]["allow_freeform"])
        self.assertEqual(self.plugin.store.list_messages(gid, topic_id=tid), [])

        # 同 idempotency_key 幂等返回原决策，绝不重复发射。
        dup = self.call_tool(
            "request_user_decision",
            group_id=gid, topic_id=tid, idempotency_key="arch-choice-1",
            title="选择事件方案", summary="重复调用", options=options,
        )["structured_content"]
        self.assertEqual(dup["decision_id"], first["decision_id"])
        self.assertEqual(dup["status"], "pending")
        self.assertFalse(dup["emitted"])
        self.assertEqual(self.emitted_events("decision_required"), [])

        # 省略 idempotency_key 时基于 canonical (group_id, topic_id, title, options) 生成稳定哈希。
        auto_1 = self.call_tool(
            "request_user_decision",
            group_id=gid, topic_id=tid,
            title="存储方案", summary="选 SQLite 还是 JSON", options=[{"id": "sqlite", "label": "SQLite"}],
        )["structured_content"]
        auto_2 = self.call_tool(
            "request_user_decision",
            group_id=gid, topic_id=tid,
            title="存储方案", summary="不同摘要不影响哈希", options=[{"id": "sqlite", "label": "SQLite"}],
        )["structured_content"]
        self.assertTrue(auto_1["emitted"])
        self.assertFalse(auto_2["emitted"])
        self.assertEqual(auto_1["decision_id"], auto_2["decision_id"])
        self.assertEqual(len(self.emitted_events("decision_required")), 1)

        # 第 3 条 pending 允许；第 4 条超过单话题上限被拒绝。
        third = self.call_tool(
            "request_user_decision",
            group_id=gid, topic_id=tid, idempotency_key="third",
            title="第三个选择", summary="最后一条额度", options=[{"id": "ok", "label": "确认"}],
        )["structured_content"]
        self.assertTrue(third["emitted"])
        self.assertEqual(len(self.emitted_events("decision_required")), 1)
        with self.assertRaisesRegex(ValueError, "上限"):
            self.call_tool(
                "request_user_decision",
                group_id=gid, topic_id=tid, idempotency_key="fourth",
                title="第四个选择", summary="应当失败", options=[{"id": "ok", "label": "确认"}],
            )
        self.assertEqual(self.emitted_events("decision_required"), [])

        # 其他话题独立计数，不受影响。
        second_topic = self.plugin.store.create_topic(gid, "并行话题")["id"]
        other = self.call_tool(
            "request_user_decision",
            group_id=gid, topic_id=second_topic, idempotency_key="arch-choice-1",
            title="另一话题选择", summary="独立额度", options=[{"id": "x", "label": "X"}],
        )["structured_content"]
        self.assertTrue(other["emitted"])
        self.assertNotEqual(other["decision_id"], first["decision_id"])
        self.assertEqual(len(self.emitted_events("decision_required")), 1)

    def test_resolve_user_decision_idempotency_and_list_pending(self):
        group, _, _ = self._setup_group(with_lead=True)
        gid, tid = group["id"], group["topic_id"]
        created = self.call_tool(
            "request_user_decision",
            group_id=gid, topic_id=tid, idempotency_key="k1",
            title="发布策略", summary="选择灰度比例",
            options=[{"id": "canary", "label": "灰度 10%"}, {"id": "full", "label": "全量"}],
            allow_freeform=False,
        )["structured_content"]
        self.emitted_events("decision_required")

        # list_pending_decisions 仅 Bot 可调用，并包含群名与话题名。
        listed = self.call_tool(
            "list_pending_decisions", caller="dot", caller_target="bots",
        )["structured_content"]["decisions"]
        self.assertEqual(len(listed), 1)
        self.assertEqual(listed[0]["decision_id"], created["decision_id"])
        self.assertEqual(listed[0]["group_name"], "方案评审")
        self.assertEqual(listed[0]["topic_title"], self.plugin.store.get_topic(tid)["title"])

        # 校验：至少提供一个字段；选项必须有效；allow_freeform=False 时禁止 option+custom_text。
        with self.assertRaisesRegex(ValueError, "至少提供"):
            self.call_tool("resolve_user_decision", caller="dot", caller_target="bots",
                           group_id=gid, decision_id=created["decision_id"])
        with self.assertRaisesRegex(ValueError, "选项无效"):
            self.call_tool("resolve_user_decision", caller="dot", caller_target="bots",
                           group_id=gid, decision_id=created["decision_id"], selected_option_id="nope")
        with self.assertRaisesRegex(ValueError, "自由文本"):
            self.call_tool("resolve_user_decision", caller="dot", caller_target="bots",
                           group_id=gid, decision_id=created["decision_id"],
                           selected_option_id="canary", custom_text="加一句")

        # 首次拍板：原子更新状态、发出指向 Lead 的群消息、触发派发。
        resolved = self.call_tool(
            "resolve_user_decision", caller="dot", caller_target="bots",
            group_id=gid, decision_id=created["decision_id"], selected_option_id="canary",
        )["structured_content"]
        self.assertFalse(resolved["already_resolved"])
        self.assertEqual(resolved["status"], "resolved")
        self.assertEqual(resolved["resolution"], {
            "selected_option_id": "canary",
            "selected_option_label": "灰度 10%",
            "custom_text": None,
        })
        messages = self.plugin.store.list_messages(gid, topic_id=tid, include_streaming=False)
        self.assertEqual(len(messages), 1)
        self.assertIn(f"@规划者 [决策已拍板 decision_id={created['decision_id']}] 发布策略", messages[0]["content"])
        self.assertIn("灰度 10%（canary）", messages[0]["content"])
        self.assertEqual(len(resolved["dispatches"]), 1)
        self.assertEqual(resolved["dispatches"][0]["target"], "规划者")

        # 重复调用 resolve_user_decision：幂等返回原结果，绝不再发群消息或触发接力。
        second = self.call_tool(
            "resolve_user_decision", caller="dot", caller_target="bots",
            group_id=gid, decision_id=created["decision_id"], selected_option_id="full",
        )["structured_content"]
        self.assertTrue(second["already_resolved"])
        self.assertEqual(second["resolution"]["selected_option_id"], "canary")
        self.assertEqual(
            len(self.plugin.store.list_messages(gid, topic_id=tid, include_streaming=False)), 1,
        )

        # resolved 后同幂等键再次 request_user_decision 也不重复发射。
        retry_req = self.call_tool(
            "request_user_decision",
            group_id=gid, topic_id=tid, idempotency_key="k1",
            title="发布策略", summary="再问一次",
            options=[{"id": "canary", "label": "灰度 10%"}],
        )["structured_content"]
        self.assertEqual(retry_req["decision_id"], created["decision_id"])
        self.assertEqual(retry_req["status"], "resolved")
        self.assertFalse(retry_req["emitted"])
        self.assertEqual(self.emitted_events("decision_required"), [])

        # list_pending_decisions 已清空。
        self.assertEqual(
            self.call_tool("list_pending_decisions", caller="dot", caller_target="bots",
                           group_id=gid, topic_id=tid)["structured_content"]["decisions"],
            [],
        )

    def test_resolve_without_lead_targets_requester_and_archive_cancels_pending(self):
        group, _, _ = self._setup_group(with_lead=False)
        gid, tid = group["id"], group["topic_id"]
        second_topic = self.plugin.store.create_topic(gid, "第二个话题")["id"]
        d1 = self.call_tool(
            "request_user_decision",
            group_id=gid, topic_id=tid, idempotency_key="d1",
            title="自由文本决策", summary="可自定义",
            options=[{"id": "a", "label": "选项 A"}],
            allow_freeform=True,
        )["structured_content"]
        d2 = self.call_tool(
            "request_user_decision",
            group_id=gid, topic_id=second_topic, idempotency_key="d2",
            title="将被话题归档取消", summary="测试归档",
            options=[{"id": "a", "label": "选项 A"}],
        )["structured_content"]
        d3 = self.call_tool(
            "request_user_decision",
            group_id=gid, topic_id=tid, idempotency_key="d3",
            title="将被群归档取消", summary="测试群归档",
            options=[{"id": "a", "label": "选项 A"}],
        )["structured_content"]
        self.emitted_events("decision_required")

        # 无 Lead 群：@原请求者，支持 custom_text。
        r1 = self.call_tool(
            "resolve_user_decision", caller="dot", caller_target="bots",
            group_id=gid, decision_id=d1["decision_id"], custom_text="先做最小闭环",
        )["structured_content"]
        self.assertFalse(r1["already_resolved"])
        msg = self.plugin.store.list_messages(gid, topic_id=tid)[0]
        self.assertIn("@执行者 [决策已拍板", msg["content"])
        self.assertIn("补充说明：先做最小闭环", msg["content"])

        # 归档 second_topic（无消息但有决策）：应正常归档且取消 d2，不影响 tid 上的 d3。
        archived_topic = self.plugin.store.archive_topic(gid, second_topic)
        self.assertEqual(archived_topic["status"], "archived")
        self.assertEqual(self.plugin.store.get_decision(d2["decision_id"])["status"], "cancelled")
        self.assertEqual(self.plugin.store.get_decision(d3["decision_id"])["status"], "pending")
        self.assertEqual(self.plugin.store.get_decision(d1["decision_id"])["status"], "resolved")
        with self.assertRaisesRegex(ValueError, "已取消"):
            self.call_tool("resolve_user_decision", caller="dot", caller_target="bots",
                           group_id=gid, decision_id=d2["decision_id"], selected_option_id="a")

        # 归档整个群：自动取消剩余 pending 决策 d3，保留已 resolved 的 d1。
        self.plugin.store.update_group(gid, archived=True)
        self.assertEqual(self.plugin.store.get_decision(d3["decision_id"])["status"], "cancelled")
        self.assertEqual(self.plugin.store.get_decision(d1["decision_id"])["status"], "resolved")
        self.assertEqual(self.plugin.store.list_pending_decisions(gid), [])

        # 恢复群后，此前已取消的 idempotency_key 可重新发起决策。
        self.plugin.store.update_group(gid, archived=False)
        recreated = self.call_tool(
            "request_user_decision",
            group_id=gid, topic_id=tid, idempotency_key="d3",
            title="重新发起", summary="取消后可重建",
            options=[{"id": "a", "label": "选项 A"}],
        )["structured_content"]
        self.assertTrue(recreated["emitted"])
        self.assertNotEqual(recreated["decision_id"], d3["decision_id"])
        self.assertEqual(len(self.emitted_events("decision_required")), 1)

    def test_existing_database_auto_migrates_group_decisions(self):
        with tempfile.TemporaryDirectory() as directory:
            db_path = Path(directory) / "groups.db"
            # 创建一个不含 group_decisions 表的旧库。
            legacy = Store(directory)
            legacy.connection.execute("DROP TABLE group_decisions")
            legacy.connection.commit()
            legacy.close()

            reopened = Store(directory)
            self.addCleanup(reopened.close)
            tables = {
                row[0] for row in reopened.connection.execute(
                    "SELECT name FROM sqlite_master WHERE type='table'"
                )
            }
            self.assertIn("group_decisions", tables)
            indexes = {
                row[0] for row in reopened.connection.execute(
                    "SELECT name FROM sqlite_master WHERE type='index' AND tbl_name='group_decisions'"
                )
            }
            self.assertIn("group_decisions_idempotency", indexes)
            self.assertTrue(db_path.exists())

    def test_request_user_decision_resolves_requester_name_for_session_callers(self):
        store = self.plugin.store
        group = store.create_group("研发", "ws")
        gid, tid = group["id"], group["topic_id"]
        codex = store.add_member(gid, "Codex执行者", "runner", max_concurrency=2)
        slot1 = store.get_or_create_instance(codex["id"], 1, topic_id=tid)
        store.update_instance(slot1["id"], session_id="codex-s1")
        options = [{"id": "a", "label": "方案 A"}, {"id": "b", "label": "方案 B"}]

        # 同群同话题：解析为真实成员名及槽位。
        same_topic = self.call_tool(
            "request_user_decision", caller="codex-s1",
            group_id=gid, topic_id=tid, idempotency_key="same-topic",
            title="同话题决策", summary="请拍板", options=options,
        )["structured_content"]
        self.assertTrue(same_topic["emitted"])
        ev1, = self.emitted_events("decision_required")
        self.assertEqual(ev1["data"]["requester_name"], "Codex执行者-1")
        self.assertEqual(store.get_decision(same_topic["decision_id"])["requester_id"], codex["id"])

        # 同群跨话题：保留真实成员名并标注跨话题，但不绑定 requester_id。
        second_tid = store.create_topic(gid, "并行话题")["id"]
        cross_topic = self.call_tool(
            "request_user_decision", caller="codex-s1",
            group_id=gid, topic_id=second_tid, idempotency_key="cross-topic",
            title="跨话题决策", summary="请拍板", options=options,
        )["structured_content"]
        self.assertTrue(cross_topic["emitted"])
        ev2, = self.emitted_events("decision_required")
        self.assertEqual(ev2["data"]["requester_name"], "Codex执行者-1（跨话题）")
        self.assertIsNone(store.get_decision(cross_topic["decision_id"])["requester_id"])

        # 未绑定会话：回退到 执行器 · caller。
        unbound = self.call_tool(
            "request_user_decision", caller="local-runner",
            group_id=gid, topic_id=second_tid, idempotency_key="unbound",
            title="未绑定决策", summary="请拍板", options=options,
        )["structured_content"]
        self.assertTrue(unbound["emitted"])
        ev3, = self.emitted_events("decision_required")
        self.assertEqual(ev3["data"]["requester_name"], "执行器 · local-runner")
        self.assertEqual(store.get_decision(unbound["decision_id"])["requester_id"], "local-runner")


if __name__ == "__main__":
    unittest.main()
