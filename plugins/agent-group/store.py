"""群聊公共消息、成员和接力状态的本地存储。"""

from __future__ import annotations

import base64
import json
import re
import sqlite3
import time
import uuid
from contextlib import ExitStack
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import Any

import avatars


DEFAULT_TOPIC_TITLE = "新话题"
EMPTY_TOPIC_PREDICATE = """
    NOT EXISTS (SELECT 1 FROM group_messages WHERE topic_id = t.id)
    AND NOT EXISTS (SELECT 1 FROM relay_runs WHERE topic_id = t.id)
    AND NOT EXISTS (SELECT 1 FROM topic_member_sessions WHERE topic_id = t.id AND session_id IS NOT NULL)
    AND NOT EXISTS (SELECT 1 FROM group_decisions WHERE topic_id = t.id)
"""
JSON_COLUMNS = {
    "rules": "rules_json",
    "mentions": "mentions_json",
    "images": "images_json",
    "pending_queue": "pending_queue_json",
    "lead_delivered": "lead_delivered_json",
    "return_results": "return_results_json",
    "options": "options_json",
    "resolution": "resolution_json",
}
IMAGE_EXTENSIONS = {"image/png": ".png", "image/jpeg": ".jpg", "image/gif": ".gif", "image/webp": ".webp"}
MAX_IMAGE_BYTES = 20 * 1024 * 1024
GROUP_FIELDS = {"rules", "name", "workspace_id", "description", "archived"}
MEMBER_SELECTION_FIELDS = ("runner_id", "model", "thinking_level", "service_tier")
MEMBER_PERMISSION_MODES = (None, "read_only", "cli_default", "auto_execute", "full_access")
_UNSET_PERMISSION = object()
MEMBER_CONFIG_FIELDS = {
    *MEMBER_SELECTION_FIELDS, "role_prompt", "is_lead", "permission_mode", "max_concurrency",
}
TEMPLATE_FIELDS = MEMBER_CONFIG_FIELDS | {"name", "sort_order", "can_edit_files"}
LEGACY_EXECUTION_FIELDS = ("session_id", "last_seen_msg_id", "prompt_seeded", "identity_prompt_hash", "delegated_thinking_level")
EXECUTION_FIELDS = (*LEGACY_EXECUTION_FIELDS, "skip_history_restore")
MEMBER_FIELDS = MEMBER_CONFIG_FIELDS | {
    *EXECUTION_FIELDS, "display_name", "color_tone", "can_edit_files", "sort_order",
}
MESSAGE_FIELDS = {
    "content", "mentions", "relay_run_id", "request_id", "session_id", "status", "tool_hint", "thinking_level",
}
RUN_FIELDS = {"pending_queue", "status", "watchdog_wakeups", "auto_returns", "lead_delivered", "return_results"}
EMPTY_EXECUTION = dict(skip_history_restore=False, session_id=None, last_seen_msg_id=0, prompt_seeded=0,
                       identity_prompt_hash=None, delegated_thinking_level=None)
OPEN_RUNS = ("active", "paused_by_control")
_AVATAR_TABLES = {
    "groups": ("group", "name"),
    "group_members": ("member", "display_name"),
    "member_templates": ("template", "name"),
}

NEXT_LEAD_ACTIVITY = """max(?, (SELECT coalesce(max(coalesce(lead_activity_at_ms, created_at_ms)) + 1, ?)
                                FROM groups))"""
SESSION_LABEL_PREFIX = """g.name || ' · ' || CASE WHEN t.title_auto = 0 OR
                          (SELECT count(*) FROM group_topics WHERE group_id = g.id) > 1
                          THEN t.title || ' · ' ELSE '' END"""

SCHEMA = """
CREATE TABLE IF NOT EXISTS groups (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    lead_activity_at_ms INTEGER,
    lead_member_id TEXT REFERENCES group_members(id) ON DELETE SET NULL,
    summary TEXT NOT NULL DEFAULT '',
    summary_until_msg_id INTEGER NOT NULL DEFAULT 0,
    topic_start_msg_id INTEGER NOT NULL DEFAULT 0,
    archived INTEGER NOT NULL DEFAULT 0,
    unread_count INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS group_members (
    id TEXT PRIMARY KEY,
    group_id TEXT NOT NULL REFERENCES groups(id),
    display_name TEXT NOT NULL COLLATE NOCASE,
    role_prompt TEXT NOT NULL DEFAULT '',
    is_lead INTEGER NOT NULL DEFAULT 0,
    can_edit_files INTEGER NOT NULL DEFAULT 1,
    runner_id TEXT NOT NULL,
    model TEXT,
    thinking_level TEXT,
    service_tier TEXT,
    permission_mode TEXT,
    color_tone TEXT NOT NULL,
    session_id TEXT UNIQUE,
    last_seen_msg_id INTEGER NOT NULL DEFAULT 0,
    prompt_seeded INTEGER NOT NULL DEFAULT 0,
    identity_prompt_hash TEXT,
    delegated_thinking_level TEXT,
    max_concurrency INTEGER NOT NULL DEFAULT 1,
    sort_order INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    UNIQUE(group_id, display_name)
);
CREATE UNIQUE INDEX IF NOT EXISTS one_group_lead ON group_members(group_id) WHERE is_lead = 1;
CREATE TABLE IF NOT EXISTS member_templates (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL COLLATE NOCASE UNIQUE,
    runner_id TEXT NOT NULL,
    model TEXT,
    thinking_level TEXT,
    service_tier TEXT,
    permission_mode TEXT,
    role_prompt TEXT NOT NULL DEFAULT '',
    is_lead INTEGER NOT NULL DEFAULT 0,
    can_edit_files INTEGER NOT NULL DEFAULT 1,
    max_concurrency INTEGER NOT NULL DEFAULT 1,
    sort_order INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS member_instances (
    id TEXT PRIMARY KEY,
    member_id TEXT NOT NULL REFERENCES group_members(id) ON DELETE CASCADE,
    group_id TEXT NOT NULL REFERENCES groups(id),
    slot_index INTEGER NOT NULL CHECK(slot_index >= 1),
    session_id TEXT UNIQUE,
    last_seen_msg_id INTEGER NOT NULL DEFAULT 0,
    prompt_seeded INTEGER NOT NULL DEFAULT 0,
    identity_prompt_hash TEXT,
    delegated_thinking_level TEXT,
    created_at_ms INTEGER NOT NULL,
    UNIQUE(member_id, slot_index)
);
CREATE INDEX IF NOT EXISTS member_instances_member ON member_instances(member_id, slot_index);
CREATE INDEX IF NOT EXISTS member_instances_group ON member_instances(group_id);
CREATE TABLE IF NOT EXISTS group_messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    group_id TEXT NOT NULL REFERENCES groups(id),
    relay_run_id TEXT REFERENCES relay_runs(id),
    sender_type TEXT NOT NULL CHECK(sender_type IN ('user', 'member', 'bot', 'system')),
    sender_id TEXT,
    sender_name TEXT NOT NULL,
    content TEXT NOT NULL,
    mentions_json TEXT NOT NULL DEFAULT '[]',
    images_json TEXT NOT NULL DEFAULT '[]',
    reply_to_msg_id INTEGER REFERENCES group_messages(id),
    request_id TEXT,
    session_id TEXT,
    status TEXT NOT NULL CHECK(status IN ('streaming', 'completed', 'failed', 'cancelled')),
    tool_hint TEXT,
    thinking_level TEXT,
    instance_slot INTEGER,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS group_message_cursor ON group_messages(group_id, id);
CREATE TABLE IF NOT EXISTS relay_runs (
    id TEXT PRIMARY KEY,
    group_id TEXT NOT NULL REFERENCES groups(id),
    trigger_msg_id INTEGER NOT NULL REFERENCES group_messages(id),
    mode TEXT NOT NULL CHECK(mode IN ('targeted', 'round_robin')),
    pending_queue_json TEXT NOT NULL DEFAULT '[]',
    watchdog_wakeups INTEGER NOT NULL DEFAULT 0,
    auto_returns INTEGER NOT NULL DEFAULT 0,
    lead_delivered_json TEXT NOT NULL DEFAULT '[]',
    return_results_json TEXT NOT NULL DEFAULT '[]',
    status TEXT NOT NULL CHECK(status IN (
        'active', 'paused_by_control', 'completed', 'stopped'
    )),
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS group_relay_runs ON relay_runs(group_id, status);
CREATE TABLE IF NOT EXISTS group_topics (
    id TEXT PRIMARY KEY,
    group_id TEXT NOT NULL REFERENCES groups(id),
    title TEXT NOT NULL,
    title_auto INTEGER NOT NULL DEFAULT 1,
    title_custom INTEGER NOT NULL DEFAULT 0,
    tab_order INTEGER,
    status TEXT NOT NULL DEFAULT 'active' CHECK(status IN ('active', 'archived')),
    summary TEXT NOT NULL DEFAULT '',
    summary_until_msg_id INTEGER NOT NULL DEFAULT 0,
    unread_count INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS group_topic_status ON group_topics(group_id, status);
CREATE TABLE IF NOT EXISTS topic_member_sessions (
    id TEXT PRIMARY KEY,
    topic_id TEXT NOT NULL REFERENCES group_topics(id),
    group_id TEXT NOT NULL REFERENCES groups(id),
    member_id TEXT NOT NULL REFERENCES group_members(id) ON DELETE CASCADE,
    slot_index INTEGER NOT NULL CHECK(slot_index >= 0),
    session_id TEXT UNIQUE,
    last_seen_msg_id INTEGER NOT NULL DEFAULT 0,
    prompt_seeded INTEGER NOT NULL DEFAULT 0,
    identity_prompt_hash TEXT,
    delegated_thinking_level TEXT,
    skip_history_restore INTEGER NOT NULL DEFAULT 0,
    reset_boundary_json TEXT,
    created_at_ms INTEGER NOT NULL,
    UNIQUE(topic_id, member_id, slot_index)
);
CREATE INDEX IF NOT EXISTS topic_session_member ON topic_member_sessions(member_id);
CREATE TABLE IF NOT EXISTS group_decisions (
    decision_id TEXT PRIMARY KEY,
    group_id TEXT NOT NULL REFERENCES groups(id),
    topic_id TEXT NOT NULL REFERENCES group_topics(id),
    idempotency_key TEXT NOT NULL,
    requester_id TEXT,
    requester_name TEXT NOT NULL,
    title TEXT NOT NULL,
    summary TEXT NOT NULL,
    options_json TEXT NOT NULL,
    allow_freeform INTEGER NOT NULL DEFAULT 1,
    status TEXT NOT NULL DEFAULT 'pending' CHECK(status IN ('pending', 'resolved', 'cancelled')),
    resolution_json TEXT,
    resolved_by TEXT,
    created_at_ms INTEGER NOT NULL,
    resolved_at_ms INTEGER
);
CREATE INDEX IF NOT EXISTS group_decisions_idempotency ON group_decisions(group_id, topic_id, idempotency_key);
CREATE INDEX IF NOT EXISTS group_decisions_scope_status ON group_decisions(group_id, topic_id, status);

"""


def now_ms() -> int:
    return time.time_ns() // 1_000_000


def execution_key(member_id: str, slot: int | None = None, *, topic_id: str | None = None):
    key = member_id if slot is None else f"{member_id}#{slot}"
    return key if topic_id is None else (topic_id, key)


def execution_name(member: dict, slot: int | None = None) -> str:
    return member["display_name"] if slot is None else f"{member['display_name']}-{slot}"


def execution_member(member: dict, instance: dict) -> dict:
    return {
        **member, **{key: instance[key] for key in EXECUTION_FIELDS},
        "instance_slot": instance["slot_index"] or None, "instance_id": instance["id"],
        "topic_id": instance["topic_id"],
    }


def same_member_selection(form: dict, saved: dict | None) -> bool:
    return saved is not None and all(form[key] == saved[key] for key in MEMBER_SELECTION_FIELDS)


def message_text(message: dict[str, Any]) -> str:
    return "\n".join(part for part in (
        message["content"],
        *(f"[图片: {image.get('filename') or '附件'}] {image['path']}" for image in message.get("images", ())),
    ) if part)


def _record(row: sqlite3.Row, directory=None) -> dict[str, Any]:
    record = {
        key: row[key] for key in row.keys()
        if key not in {"alias", "max_hops", "hops_used", "recent_speakers_json", "tab_order", "lead_activity_at_ms"}
    }
    for name, column in JSON_COLUMNS.items():
        if column in record:
            raw = record.pop(column)
            record[name] = json.loads(raw) if raw is not None else None
    if "avatar_json" in record:
        if "display_name" in record:
            scope, entity_name = "member", record["display_name"]
        elif "runner_id" in record:
            scope, entity_name = "template", record["name"]
        else:
            scope, entity_name = "group", record["name"]
        record["avatar"] = avatars.decode(record.pop("avatar_json"), directory, scope, record["id"], entity_name)
    record.pop("reset_boundary_json", None)
    if "skip_history_restore" in record:
        record["skip_history_restore"] = bool(record["skip_history_restore"])
    if "allow_freeform" in record:
        record["allow_freeform"] = bool(record["allow_freeform"])
    return record


def _group_changes(changes: dict[str, Any]) -> None:
    for field, label in (("name", "群名"), ("workspace_id", "工作区")):
        if field in changes:
            changes[field] = changes[field].strip()
            if not changes[field]:
                raise ValueError(f"{label}不能为空")


def _validate_member_config(changes: dict[str, Any], name_field: str, name_label: str) -> None:
    if "permission_mode" in changes or "can_edit_files" in changes:
        permission = changes.get("permission_mode", None if changes.get("can_edit_files") else "read_only")
        if permission not in MEMBER_PERMISSION_MODES:
            raise ValueError("执行权限无效")
        changes.update(permission_mode=permission, can_edit_files=permission != "read_only")
    if "max_concurrency" in changes and (
        type(changes["max_concurrency"]) is not int or not 1 <= changes["max_concurrency"] <= 5
    ):
        raise ValueError("并发上限须为 1 到 5")
    if name_field in changes:
        name = changes[name_field].strip()
        if not name or len(name) > 32:
            raise ValueError(f"{name_label}须为 1 到 32 个字符")
        if name.lower() == "all":
            raise ValueError("all 为群发保留名称")
        changes[name_field] = name
    if "runner_id" in changes:
        changes["runner_id"] = changes["runner_id"].strip()
        if not changes["runner_id"]:
            raise ValueError("执行器不能为空")


class Store:
    def __init__(self, data_dir: str | Path | None = None) -> None:
        self._data_dir = Path(data_dir).resolve() if data_dir is not None else None
        self._temporary_data = None
        if data_dir is None:
            path = ":memory:"
        else:
            directory = self._data_dir
            directory.mkdir(parents=True, exist_ok=True)
            path = str(directory / "groups.db")
        self.connection = sqlite3.connect(path)
        self.connection.row_factory = sqlite3.Row
        self.connection.execute("PRAGMA busy_timeout = 5000")
        self.connection.execute("PRAGMA journal_mode = WAL")
        self.connection.execute("PRAGMA synchronous = NORMAL")
        self.connection.executescript(SCHEMA)
        self._migrate_bot_messages()
        self.connection.execute("PRAGMA foreign_keys = ON")
        # 覆盖流式批量落盘、终态和重启恢复，同一毫秒内乱序完结也能推进巡检游标。
        self.connection.execute("""
            CREATE TEMP TRIGGER group_message_activity AFTER UPDATE ON group_messages BEGIN
                UPDATE groups SET updated_at_ms = max(updated_at_ms + 1, NEW.updated_at_ms)
                WHERE id = NEW.group_id;
            END
        """)
        for table, column, column_type in (
            ("topic_member_sessions", "skip_history_restore", "INTEGER NOT NULL DEFAULT 0"),
            ("topic_member_sessions", "reset_boundary_json", "TEXT"),
            ("groups", "lead_activity_at_ms", "INTEGER"),
            ("groups", "avatar_json", "TEXT"),
            ("group_members", "avatar_json", "TEXT"),
            ("member_templates", "avatar_json", "TEXT"),
            ("group_messages", "thinking_level", "TEXT"),
            ("group_messages", "instance_slot", "INTEGER"),
            ("group_messages", "images_json", "TEXT NOT NULL DEFAULT '[]'"),
            ("group_members", "identity_prompt_hash", "TEXT"),
            ("group_members", "delegated_thinking_level", "TEXT"),
            ("member_instances", "delegated_thinking_level", "TEXT"),
            ("group_members", "max_concurrency", "INTEGER NOT NULL DEFAULT 1"),
            ("group_members", "service_tier", "TEXT"),
            ("member_templates", "service_tier", "TEXT"),
            ("groups", "rules_json", "TEXT NOT NULL DEFAULT '{}'"),
            ("groups", "topic_start_msg_id", "INTEGER NOT NULL DEFAULT 0"),
            ("groups", "active_topic_id", "TEXT REFERENCES group_topics(id)"),
            ("group_topics", "title_custom", "INTEGER NOT NULL DEFAULT 0"),
            ("group_topics", "tab_order", "INTEGER"),
            ("group_messages", "turn_segment", "INTEGER"),
            ("group_messages", "steer_continued", "INTEGER NOT NULL DEFAULT 0"),
            ("group_messages", "hidden", "INTEGER NOT NULL DEFAULT 0"),
            ("group_messages", "steered_from_msg_id", "INTEGER REFERENCES group_messages(id)"),
            ("group_messages", "directed_name", "TEXT"),
            ("group_messages", "directed_start", "INTEGER"),
            ("group_messages", "topic_id", "TEXT REFERENCES group_topics(id)"),
            ("relay_runs", "topic_id", "TEXT REFERENCES group_topics(id)"),
            ("relay_runs", "watchdog_wakeups", "INTEGER NOT NULL DEFAULT 0"),
            ("relay_runs", "auto_returns", "INTEGER NOT NULL DEFAULT 0"),
            ("relay_runs", "lead_delivered_json", "TEXT NOT NULL DEFAULT '[]'"),
            ("relay_runs", "return_results_json", "TEXT NOT NULL DEFAULT '[]'"),
        ):
            if not any(row["name"] == column for row in self.connection.execute(f"PRAGMA table_info({table})")):
                self.connection.execute(f"ALTER TABLE {table} ADD COLUMN {column} {column_type}")
        with self.connection:
            self.connection.execute("BEGIN")
            self.connection.create_function("python_strip", 1, str.strip)
            self.connection.execute("""
                UPDATE groups SET lead_activity_at_ms = coalesce(
                    (SELECT max(coalesce(m.updated_at_ms, m.created_at_ms))
                     FROM group_messages m
                     WHERE m.group_id = groups.id AND m.sender_type = 'member'
                       AND groups.lead_member_id IS NOT NULL AND m.sender_id = groups.lead_member_id
                       AND m.status = 'completed' AND (python_strip(m.content) != '' OR m.images_json != '[]')),
                    groups.created_at_ms
                ) WHERE lead_activity_at_ms IS NULL
            """)
            self.connection.create_function("python_strip", 1, None)
            for table in ("group_members", "member_templates"):
                if not any(row["name"] == "permission_mode" for row in self.connection.execute(f"PRAGMA table_info({table})")):
                    self.connection.execute(f"ALTER TABLE {table} ADD COLUMN permission_mode TEXT")
                    self.connection.execute(f"UPDATE {table} SET permission_mode = 'read_only' WHERE can_edit_files = 0")
        # 旧表的必填历史列没有默认值，插入时补值即可保留原表与外键。
        self._legacy_hops_tables = {
            table for table in ("groups", "relay_runs")
            if any(column["name"] == "max_hops" for column in self.connection.execute(f"PRAGMA table_info({table})"))
        }
        self._legacy_alias_column = any(
            column["name"] == "alias"
            for column in self.connection.execute("PRAGMA table_info(group_members)")
        )
        self.connection.executescript("""
            CREATE INDEX IF NOT EXISTS topic_message_cursor ON group_messages(topic_id, id);
            CREATE INDEX IF NOT EXISTS topic_member_messages
                ON group_messages(topic_id, sender_id, id) WHERE sender_type = 'member';
            CREATE INDEX IF NOT EXISTS topic_relay_runs ON relay_runs(topic_id, status);
        """)
        self._message_deltas: dict[int, list[str]] = {}
        self._migrate_topics()
        self._refresh_session_bindings()

    def _migrate_bot_messages(self) -> None:
        db = self.connection
        ddl = db.execute("SELECT sql FROM sqlite_master WHERE type='table' AND name='group_messages'").fetchone()[0]
        if "'brain'" not in ddl:
            return
        # 回复与接力记录均引用消息 ID。先复制再换表，提交前校验所有引用。
        db.execute("PRAGMA foreign_keys = OFF")
        with db:
            db.execute("BEGIN IMMEDIATE")
            old_seq = db.execute(
                "SELECT coalesce(max(seq), 0) FROM sqlite_sequence WHERE name='group_messages'"
            ).fetchone()[0]
            objects = db.execute(
                """SELECT sql FROM sqlite_master WHERE tbl_name='group_messages'
                   AND type IN ('index','trigger') AND sql IS NOT NULL"""
            ).fetchall()
            definition = ddl[ddl.index("("):].replace("'brain'", "'bot'")
            db.execute(f"CREATE TABLE group_messages_new {definition}")
            columns = [
                "CASE sender_type WHEN 'brain' THEN 'bot' ELSE sender_type END"
                if name == "sender_type" else '"' + name.replace('"', '""') + '"'
                for (name,) in db.execute("SELECT name FROM pragma_table_info('group_messages') ORDER BY cid")
            ]
            db.execute(f"INSERT INTO group_messages_new SELECT {', '.join(columns)} FROM group_messages")
            db.execute("DROP TABLE group_messages")
            db.execute("ALTER TABLE group_messages_new RENAME TO group_messages")
            # 复制现存行不会带上已删除消息的最高 ID，空表也可能没有序列记录。
            db.execute("DELETE FROM sqlite_sequence WHERE name='group_messages'")
            db.execute(
                """INSERT INTO sqlite_sequence(name, seq)
                   SELECT 'group_messages', max(?, coalesce(max(id), 0)) FROM group_messages""", (old_seq,)
            )
            for (sql,) in objects:
                db.execute(sql)
            if db.execute("PRAGMA foreign_key_check").fetchone():
                raise sqlite3.IntegrityError("迁移群聊消息后存在无效外键")

    def close(self) -> None:
        self.flush_message_deltas()
        self.connection.close()
        if self._temporary_data is not None:
            self._temporary_data.cleanup()

    def _one(self, sql: str, params: tuple) -> dict[str, Any] | None:
        row = self.connection.execute(sql, params).fetchone()
        return _record(row, self._data_dir) if row is not None else None

    def _many(self, sql: str, params: tuple = ()) -> list[dict[str, Any]]:
        return [_record(row, self._data_dir) for row in self.connection.execute(sql, params)]

    def _data_path(self, name):
        if self._data_dir is None:
            self._temporary_data = TemporaryDirectory(prefix="tether-agent-group-")
            self._data_dir = Path(self._temporary_data.name)
        return self._data_dir / name

    def import_avatar(self, source):
        return avatars.import_image(source, self._data_path("avatars"))

    def clean_avatars(self, drafts):
        if self._data_dir is None:
            return
        directory = self._data_dir / "avatars"
        if not directory.is_dir():
            return
        keep = {form["avatar"].get("src") for form in drafts if form and "avatar" in form}
        for table in ("groups", "group_members", "member_templates"):
            for row in self.connection.execute(f"SELECT avatar_json FROM {table} WHERE avatar_json IS NOT NULL"):
                keep.add(avatars.decode(row[0], self._data_dir, "member", "").get("src"))
        for file in directory.glob("*.png"):
            if str(file) not in keep and avatars.MANAGED_NAME.fullmatch(file.name):
                file.unlink(missing_ok=True)

    def _update(
        self, table: str, row_id: str | int, changes: dict[str, Any], allowed: set[str], *, avatar=None,
    ) -> None:
        if not changes.keys() <= allowed:
            raise ValueError("包含无法修改的字段")
        fields = {
            JSON_COLUMNS.get(name, name): json.dumps(value, ensure_ascii=False)
            if name in JSON_COLUMNS else value
            for name, value in changes.items()
        }
        if avatar is None and table in _AVATAR_TABLES:
            scope, name_field = _AVATAR_TABLES[table]
            if name_field in changes:
                row = self.connection.execute(
                    f"SELECT {name_field}, avatar_json FROM {table} WHERE id = ?", (row_id,),
                ).fetchone()
                if row is not None and changes[name_field] != row[0] and row[1]:
                    old_name, raw_avatar = row[0], row[1]
                    entity_id = str(row_id)
                    current = avatars.decode(raw_avatar, self._data_dir, scope, entity_id, old_name)
                    if avatars.is_default_seed(scope, current["seed"], old_name, entity_id):
                        new_seed = avatars.seed_for_name(scope, changes[name_field], entity_id)
                        if new_seed != current["seed"]:
                            avatar = {**current, "seed": new_seed}
        if avatar is not None:
            fields["avatar_json"] = avatars.encode(avatar)
        if table not in {"group_members", "topic_member_sessions"}:
            fields["updated_at_ms"] = now_ms()
        if fields:
            assignments = ", ".join(
                "updated_at_ms = max(updated_at_ms + 1, ?)" if table == "groups" and name == "updated_at_ms"
                else f"{name} = ?" for name in fields
            )
            self.connection.execute(
                f"UPDATE {table} SET {assignments} WHERE id = ?", (*fields.values(), row_id),
            )

    def create_group(
        self, name: str, workspace_id: str, description: str = "", *, members=(),
    ) -> dict[str, Any]:
        group_id = uuid.uuid4().hex
        fields = {"name": name, "workspace_id": workspace_id}
        _group_changes(fields)
        names = set()
        if sum(member["is_lead"] for member in members) > 1:
            raise ValueError("群聊只能设置一位 Lead")
        for member in members:
            _validate_member_config(member, "display_name", "显示名")
            maximum = member["max_concurrency"]
            aliases = {member["display_name"].casefold()}
            if maximum > 1:
                aliases.update(execution_name(member, slot).casefold() for slot in range(1, maximum + 1))
            if aliases & names:
                raise ValueError("成员显示名或槽位点名冲突")
            names.update(aliases)
        ts = now_ms()
        legacy = "groups" in self._legacy_hops_tables
        with self.connection:
            self.connection.execute(
                f"""INSERT INTO groups (id, name, workspace_id, description,
                   created_at_ms, updated_at_ms, lead_activity_at_ms{", max_hops" if legacy else ""})
                   VALUES (?, ?, ?, ?, ?, ?, {NEXT_LEAD_ACTIVITY}{", 4" if legacy else ""})""",
                (group_id, fields["name"], fields["workspace_id"], description.strip(), ts, ts, ts, ts),
            )
            self._insert_topic(group_id, DEFAULT_TOPIC_TITLE, ts)
            for member in members:
                self._insert_member(group_id, uuid.uuid4().hex, member)
        return self.get_group(group_id)

    def bump_group_lead_activity(self, group_id: str, ts: int | None = None) -> None:
        if ts is None:
            ts = now_ms()
        with self.connection:
            self.connection.execute(
                f"UPDATE groups SET lead_activity_at_ms = {NEXT_LEAD_ACTIVITY} WHERE id = ?",
                (ts, ts, group_id),
            )

    def get_group(self, group_id: str, topic_id: str | None = None) -> dict[str, Any] | None:
        group = self._one("SELECT * FROM groups WHERE id = ?", (group_id,))
        if group is not None:
            topic = self.get_topic(topic_id or group["active_topic_id"])
            if topic is None or topic["group_id"] != group_id:
                raise ValueError("未找到群聊话题")
            group.update(topic_id=topic["id"], summary=topic["summary"],
                         summary_until_msg_id=topic["summary_until_msg_id"])
            group["unread_count"] = self.connection.execute(
                "SELECT coalesce(sum(unread_count), 0) FROM group_topics WHERE group_id = ? AND status = 'active'",
                (group_id,),
            ).fetchone()[0]
        return group

    def list_groups(self, include_archived: bool = False) -> list[dict[str, Any]]:
        return self._many(
            """SELECT g.id, g.name, g.workspace_id, g.description, g.lead_member_id, g.avatar_json,
                      g.active_topic_id, g.archived, g.created_at_ms, g.updated_at_ms, t.summary, t.summary_until_msg_id,
                      (SELECT coalesce(sum(unread_count), 0) FROM group_topics
                        WHERE group_id = g.id AND status = 'active') AS unread_count,
                      m.sender_name AS last_message_sender,
                      CASE WHEN m.sender_type = 'system' AND m.content LIKE '新话题：%' THEN '开启新话题'
                      WHEN m.images_json != '[]' THEN '[图片]' ||
                          CASE WHEN m.content != '' THEN ' ' || substr(m.content, 1, 160) ELSE '' END
                      ELSE substr(m.content, 1, 160) END AS last_message_preview,
                      m.created_at_ms AS last_message_at_ms,
                      (SELECT count(*) FROM group_members WHERE group_id = g.id) AS member_count
               FROM groups AS g JOIN group_topics AS t ON t.id = g.active_topic_id
               LEFT JOIN group_messages AS m ON m.id = (
                   SELECT id FROM group_messages WHERE hidden = 0 AND group_id = g.id
                   AND topic_id IN (SELECT id FROM group_topics WHERE group_id = g.id AND status = 'active')
                   AND NOT (sender_type = 'system' AND sender_name = '上下文重置')
                   AND (status != 'streaming' OR content != '' OR images_json != '[]')
                   ORDER BY id DESC LIMIT 1
               )
               WHERE g.archived = 0 OR ?
               ORDER BY coalesce(g.lead_activity_at_ms, g.created_at_ms) DESC, g.created_at_ms DESC, g.rowid DESC""",
            (include_archived,),
        )

    def update_group(self, group_id: str, *, before_archive=None, avatar=None, **changes: Any) -> dict[str, Any]:
        group = self.get_group(group_id)
        if group is None:
            raise KeyError(group_id)
        _group_changes(changes)
        lead = changes.pop("lead_member_id", group["lead_member_id"])
        if lead is not None and not self._one("SELECT id FROM group_members WHERE id = ? AND group_id = ?", (lead, group_id)):
            raise ValueError("Lead 必须是群内成员")
        if changes.get("archived") and not group["archived"] and before_archive:
            before_archive()
        with self.connection:
            if lead != group["lead_member_id"]:
                self._set_lead(group_id, lead)
                self._invalidate_roster(group_id)
            self._update("groups", group_id, changes, GROUP_FIELDS, avatar=avatar)
            if changes.get("archived") and not group["archived"]:
                self._cancel_pending_decisions_locked(group_id)
            if any(field in changes and changes[field] != group[field] for field in ("name", "description")):
                self._invalidate_roster(group_id)
        return self.get_group(group_id)

    def _migrate_topics(self) -> None:
        groups = self._many("SELECT * FROM groups WHERE active_topic_id IS NULL")
        archived_topics = []
        fields = ", ".join(LEGACY_EXECUTION_FIELDS)
        with self.connection:
            for group in groups:
                group_id = group["id"]
                starts = self._many(
                    """SELECT id, created_at_ms FROM group_messages WHERE group_id = ?
                       AND (id = ? OR (sender_type = 'system' AND sender_name = '系统'))
                       ORDER BY id""",
                    (group_id, group["topic_start_msg_id"]),
                )
                if not starts or self.count_messages(group_id, before_id=starts[0]["id"]):
                    starts.insert(0, {"id": 0, "created_at_ms": group["created_at_ms"]})
                for index, start in enumerate(starts):
                    active = index == len(starts) - 1
                    before = None if active else starts[index + 1]["id"]
                    first = self._one(
                        """SELECT content, mentions_json FROM group_messages WHERE group_id = ?
                           AND id >= ? AND (? IS NULL OR id < ?) AND sender_type != 'system'
                           ORDER BY id LIMIT 1""",
                        (group_id, start["id"], before, before),
                    )
                    title = self._title_from_message(first["content"], first["mentions"]) if first else ""
                    topic_id = self._insert_topic(
                        group_id, title or DEFAULT_TOPIC_TITLE, start["created_at_ms"],
                        status="active" if active else "archived", title_auto=not (title or first),
                    )
                    self.connection.execute(
                        """UPDATE group_messages SET topic_id = ? WHERE group_id = ?
                           AND id >= ? AND (? IS NULL OR id < ?)""",
                        (topic_id, group_id, start["id"], before, before),
                    )
                    if active:
                        self._update("group_topics", topic_id, {
                            key: group[key] for key in ("summary", "summary_until_msg_id", "unread_count")
                        }, {"summary", "summary_until_msg_id", "unread_count"})
                        for table, member, slot, predicate in (
                            ("group_members", "id", "0", "max_concurrency = 1"),
                            ("member_instances", "member_id", "slot_index", "1"),
                        ):
                            self.connection.execute(
                                f"""INSERT OR IGNORE INTO topic_member_sessions
                                    (id, topic_id, group_id, member_id, slot_index, {fields}, created_at_ms)
                                    SELECT lower(hex(randomblob(16))), ?, group_id, {member}, {slot}, {fields}, created_at_ms
                                    FROM {table} WHERE group_id = ? AND {predicate}""",
                                (topic_id, group_id),
                            )
                    else:
                        archived_topics.append(topic_id)
                self.connection.execute(
                    """UPDATE relay_runs SET topic_id = (SELECT topic_id FROM group_messages WHERE id = trigger_msg_id)
                       WHERE group_id = ?""",
                    (group_id,),
                )
            # 当前绑定优先，历史绑定按最新消息补齐，每个宿主会话只归属一个槽位。
            if archived_topics:
                for row in self.connection.execute(
                    """SELECT m.topic_id, m.group_id, m.sender_id, CASE
                                  WHEN coalesce(m.instance_slot, 0) <= 1 THEN (b.max_concurrency > 1)
                                  ELSE m.instance_slot END, m.session_id, m.id, m.created_at_ms
                       FROM group_messages m JOIN group_topics t ON t.id = m.topic_id
                       JOIN group_members b ON b.id = m.sender_id AND b.group_id = m.group_id
                       WHERE t.status = 'archived' AND m.sender_type = 'member' AND m.session_id IS NOT NULL
                       AND m.session_id != '' AND coalesce(m.instance_slot, 0) BETWEEN 0 AND b.max_concurrency
                       ORDER BY m.id DESC""",
                ):
                    self.connection.execute(
                        """INSERT OR IGNORE INTO topic_member_sessions
                           (id, topic_id, group_id, member_id, slot_index, session_id, last_seen_msg_id, created_at_ms)
                           VALUES (?, ?, ?, ?, ?, ?, ?, ?)""",
                        (uuid.uuid4().hex, *row),
                    )

    @staticmethod
    def _title_from_message(content: str, mentions: list | tuple) -> str:
        content = content.lstrip()
        if mentions:
            names = "|".join(re.escape(name) for name in sorted(mentions, key=len, reverse=True))
            pattern = re.compile(rf"^@(?:{names})(?![\w-])(?:\[[^\]\n]*\]|【[^】\n]*】)?[\s:：,，、。.!！]*",
                                 re.IGNORECASE)
            while match := pattern.match(content):
                content = content[match.end():]
        else:
            content = re.sub(r"^(?:@[^\s@\[【:：,，、。.!！]+(?:\[[^\]\n]*\]|【[^】\n]*】)?[\s:：,，、。.!！]*)+",
                             "", content)
        return " ".join(content.split())[:18]

    def _insert_topic(self, group_id, title, ts, *, status="active", title_auto=True, title_custom=False) -> str:
        topic_id = uuid.uuid4().hex
        self.connection.execute(
            """INSERT INTO group_topics (id, group_id, title, title_auto, title_custom, status, created_at_ms, updated_at_ms)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?)""",
            (topic_id, group_id, title, title_auto, title_custom, status, ts, ts),
        )
        if status == "active":
            self.connection.execute("UPDATE groups SET active_topic_id = ? WHERE id = ?", (topic_id, group_id))
        return topic_id

    def get_topic(self, topic_id: str) -> dict[str, Any] | None:
        return self._one("SELECT * FROM group_topics WHERE id = ?", (topic_id,))

    def list_topics(self, group_id: str, *, status: str | None = None) -> list[dict[str, Any]]:
        # 仅活动标签采用手动顺序。旧库和新增话题的空序号按原 rowid 追加，
        # 历史记录和搜索结果的话题编号继续按创建顺序计算。
        if status == "active":
            return self._many(
                """SELECT * FROM group_topics WHERE group_id = ? AND status = 'active'
                   ORDER BY tab_order IS NULL, tab_order, rowid""", (group_id,),
            )
        return self._many(
            "SELECT * FROM group_topics WHERE group_id = ? AND (? IS NULL OR status = ?) ORDER BY rowid",
            (group_id, status, status),
        )

    def reorder_topics(self, group_id, source, target, ids):
        if not isinstance(ids, list) or not all(isinstance(key, str) for key in ids):
            raise ValueError("话题顺序必须是 ID 列表")
        with self.connection:
            current = [topic["id"] for topic in self.list_topics(group_id, status="active")]
            if source not in current or target not in current:
                raise ValueError("拖动的话题已不在当前群聊中")
            index = current.index(target)
            current.remove(source)
            current.insert(index, source)
            if ids != current:
                raise ValueError("话题列表已变化，请重新拖动")
            self.connection.executemany(
                """UPDATE group_topics SET tab_order = ?
                   WHERE group_id = ? AND id = ? AND status = 'active'""",
                ((rank, group_id, key) for rank, key in enumerate(ids)),
            )

    def topic_messages_summary(self, group_id):
        return self._many(
            """SELECT t.*, m.id AS latest_message_id, m.sender_name AS last_message_sender,
                      CASE WHEN m.images_json != '[]' THEN '[图片] ' || substr(m.content, 1, 160)
                           ELSE substr(m.content, 1, 160) END AS last_message_preview,
                      m.created_at_ms AS last_message_at_ms
               FROM group_topics t LEFT JOIN group_messages m ON m.id = (
                   SELECT max(id) FROM group_messages WHERE topic_id = t.id AND hidden = 0 AND status != 'streaming'
                   AND NOT (sender_type = 'system' AND sender_name = '上下文重置')
               ) WHERE t.group_id = ? ORDER BY t.rowid""", (group_id,),
        )

    def is_topic_empty(self, topic_id: str) -> bool:
        return self.connection.execute(
            f"SELECT 1 FROM group_topics t WHERE t.id = ? AND {EMPTY_TOPIC_PREDICATE}", (topic_id,),
        ).fetchone() is not None

    def empty_topic_ids(self, group_id: str) -> set[str]:
        return {row[0] for row in self.connection.execute(
            f"SELECT t.id FROM group_topics t WHERE t.group_id = ? AND t.status = 'active' AND {EMPTY_TOPIC_PREDICATE}",
            (group_id,),
        )}

    def _advance_topic_activity(self, group_id: str) -> None:
        # 旧库的最新活动可能只记在话题上，归档或删除前先把该游标推进到群记录。
        self.connection.execute(
            """UPDATE groups SET updated_at_ms = max(updated_at_ms + 1, ?,
                   (SELECT coalesce(max(updated_at_ms), 0) + 1 FROM group_topics
                    WHERE group_id = groups.id AND status = 'active'))
               WHERE id = ?""", (now_ms(), group_id),
        )

    def create_topic(self, group_id: str, title: str | None = None) -> dict[str, Any]:
        group = self.get_group(group_id)
        if not group or group["archived"]:
            raise ValueError("群聊不存在或已归档")
        if title is not None and not 1 <= len(title.strip()) <= 80:
            raise ValueError("话题标题须为 1 到 80 个字符")
        with self.connection:
            topic_id = self._insert_topic(
                group_id, title.strip() if title is not None else DEFAULT_TOPIC_TITLE,
                now_ms(), title_auto=title is None, title_custom=title is not None,
            )
            self._advance_topic_activity(group_id)
        return self.get_topic(topic_id)

    def update_topic(self, topic_id: str, *, title: str) -> dict[str, Any]:
        title = title.strip()
        if not 1 <= len(title) <= 80:
            raise ValueError("话题标题须为 1 到 80 个字符")
        topic = self.get_topic(topic_id)
        if topic is None:
            raise KeyError("未找到群聊话题")
        with self.connection:
            self._advance_topic_activity(topic["group_id"])
            self._update("group_topics", topic_id, {"title": title, "title_auto": 0, "title_custom": 1},
                         {"title", "title_auto", "title_custom"})
        return self.get_topic(topic_id)

    def apply_generated_title(self, group_id: str, topic_id: str, title: str) -> bool:
        with self.connection:
            changed = self.connection.execute(
                """UPDATE group_topics SET title = ?
                   WHERE id = ? AND group_id = ? AND title_custom = 0 AND status = 'active'
                     AND EXISTS (SELECT 1 FROM groups WHERE id = group_topics.group_id AND archived = 0)""",
                (title, topic_id, group_id),
            ).rowcount == 1
            if changed:
                self._advance_topic_activity(group_id)
            return changed

    def select_topic(self, group_id: str, topic_id: str) -> None:
        topic = self.get_topic(topic_id)
        if topic is None or topic["group_id"] != group_id or topic["status"] != "active":
            raise ValueError("未找到进行中的话题")
        with self.connection:
            self.connection.execute("UPDATE groups SET active_topic_id = ? WHERE id = ?", (topic_id, group_id))

    def archive_topic(self, group_id: str, topic_id: str) -> dict[str, Any]:
        group = self.get_group(group_id, topic_id)
        if group is None or group["archived"]:
            raise ValueError("群聊不存在或已归档")
        with self.connection:
            topic = self.get_topic(topic_id)
            self._advance_topic_activity(group_id)
            if group["active_topic_id"] == topic_id:
                remaining = [t for t in self.list_topics(group_id, status="active") if t["id"] != topic_id]
                if remaining:
                    self.connection.execute("UPDATE groups SET active_topic_id = ? WHERE id = ?",
                                            (remaining[-1]["id"], group_id))
                else:
                    self._insert_topic(group_id, DEFAULT_TOPIC_TITLE, now_ms())
            if topic["status"] == "active" and self.is_topic_empty(topic_id):
                self.connection.execute(
                    "DELETE FROM topic_member_sessions WHERE topic_id = ? AND session_id IS NULL", (topic_id,),
                )
                self.connection.execute("DELETE FROM group_topics WHERE id = ?", (topic_id,))
                return {**topic, "status": "deleted"}
            self._update("group_topics", topic_id, {"status": "archived", "tab_order": None}, {"status", "tab_order"})
            self._cancel_pending_decisions_locked(group_id, topic_id)
        return self.get_topic(topic_id)

    def _cancel_pending_decisions_locked(self, group_id: str, topic_id: str | None = None) -> int:
        ts = now_ms()
        if topic_id is None:
            cursor = self.connection.execute(
                """UPDATE group_decisions SET status = 'cancelled', resolved_at_ms = ?
                   WHERE group_id = ? AND status = 'pending'""",
                (ts, group_id),
            )
        else:
            cursor = self.connection.execute(
                """UPDATE group_decisions SET status = 'cancelled', resolved_at_ms = ?
                   WHERE group_id = ? AND topic_id = ? AND status = 'pending'""",
                (ts, group_id, topic_id),
            )
        return cursor.rowcount

    def cancel_pending_decisions(self, group_id: str, topic_id: str | None = None) -> int:
        with self.connection:
            return self._cancel_pending_decisions_locked(group_id, topic_id)

    def cancel_decision(self, group_id: str, decision_id: str) -> bool:
        with self.connection:
            cursor = self.connection.execute(
                """UPDATE group_decisions SET status = 'cancelled', resolved_at_ms = ?
                   WHERE group_id = ? AND decision_id = ? AND status = 'pending'""",
                (now_ms(), group_id, decision_id),
            )
            return cursor.rowcount == 1

    def get_decision(self, decision_id: str) -> dict[str, Any] | None:
        return self._one("SELECT * FROM group_decisions WHERE decision_id = ?", (decision_id,))

    def find_decision_by_key(
        self, group_id: str, topic_id: str, idempotency_key: str, *, include_cancelled: bool = False,
    ) -> dict[str, Any] | None:
        if include_cancelled:
            return self._one(
                """SELECT * FROM group_decisions
                   WHERE group_id = ? AND topic_id = ? AND idempotency_key = ?
                   ORDER BY created_at_ms DESC, rowid DESC LIMIT 1""",
                (group_id, topic_id, idempotency_key),
            )
        return self._one(
            """SELECT * FROM group_decisions
               WHERE group_id = ? AND topic_id = ? AND idempotency_key = ?
                 AND status IN ('pending', 'resolved')
               ORDER BY created_at_ms DESC, rowid DESC LIMIT 1""",
            (group_id, topic_id, idempotency_key),
        )

    def count_pending_decisions(self, group_id: str, topic_id: str | None = None) -> int:
        if topic_id is None:
            row = self.connection.execute(
                "SELECT count(*) FROM group_decisions WHERE group_id = ? AND status = 'pending'",
                (group_id,),
            ).fetchone()
        else:
            row = self.connection.execute(
                "SELECT count(*) FROM group_decisions WHERE group_id = ? AND topic_id = ? AND status = 'pending'",
                (group_id, topic_id),
            ).fetchone()
        return int(row[0]) if row else 0

    def create_decision(
        self,
        group_id: str,
        topic_id: str,
        idempotency_key: str,
        requester_id: str | None,
        requester_name: str,
        title: str,
        summary: str,
        options: list[dict[str, Any]],
        allow_freeform: bool = True,
        *,
        decision_id: str | None = None,
    ) -> dict[str, Any]:
        decision_id = decision_id or f"dec_{uuid.uuid4().hex[:16]}"
        created = now_ms()
        with self.connection:
            self.connection.execute(
                """INSERT INTO group_decisions
                   (decision_id, group_id, topic_id, idempotency_key, requester_id, requester_name,
                    title, summary, options_json, allow_freeform, status, created_at_ms)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?)""",
                (
                    decision_id, group_id, topic_id, idempotency_key, requester_id, requester_name,
                    title, summary, json.dumps(options, ensure_ascii=False), 1 if allow_freeform else 0,
                    created,
                ),
            )
        return self.get_decision(decision_id)

    def resolve_decision(
        self, group_id: str, decision_id: str, resolution: dict[str, Any], resolved_by: str,
    ) -> tuple[dict[str, Any], bool]:
        with self.connection:
            cursor = self.connection.execute(
                """UPDATE group_decisions
                   SET status = 'resolved', resolution_json = ?, resolved_by = ?, resolved_at_ms = ?
                   WHERE decision_id = ? AND group_id = ? AND status = 'pending'""",
                (json.dumps(resolution, ensure_ascii=False), resolved_by, now_ms(), decision_id, group_id),
            )
            if cursor.rowcount == 1:
                return self.get_decision(decision_id), True
            existing = self._one(
                "SELECT * FROM group_decisions WHERE decision_id = ? AND group_id = ?",
                (decision_id, group_id),
            )
        if existing is None:
            raise KeyError("在群聊中未找到该决策")
        if existing["status"] == "cancelled":
            raise ValueError("该决策已取消")
        return existing, False

    def list_pending_decisions(
        self, group_id: str | None = None, topic_id: str | None = None,
    ) -> list[dict[str, Any]]:
        clauses = ["d.status = 'pending'"]
        params: list[Any] = []
        if group_id is not None:
            clauses.append("d.group_id = ?")
            params.append(group_id)
        else:
            clauses.append("g.archived = 0")
        if topic_id is not None:
            clauses.append("d.topic_id = ?")
            params.append(topic_id)
        where = " AND ".join(clauses)
        return self._many(
            f"""SELECT d.*, g.name AS group_name, t.title AS topic_title
                FROM group_decisions d
                JOIN groups g ON g.id = d.group_id
                JOIN group_topics t ON t.id = d.topic_id
                WHERE {where}
                ORDER BY d.created_at_ms ASC, d.rowid ASC""",
            tuple(params),
        )

    def reopen_topic(self, group_id: str, topic_id: str, *, select=True) -> dict[str, Any]:
        group = self.get_group(group_id, topic_id)
        if not group or group["archived"]:
            raise ValueError("群聊不存在或已归档")
        with self.connection:
            self._update("group_topics", topic_id, {"status": "active"}, {"status"})
            self._advance_topic_activity(group_id)
            if select:
                self.connection.execute("UPDATE groups SET active_topic_id = ? WHERE id = ?", (topic_id, group_id))
        return self.get_topic(topic_id)

    def clear_topic_summary(self, topic_id: str) -> None:
        with self.connection:
            self._update("group_topics", topic_id, {"summary": "", "summary_until_msg_id": 0},
                         {"summary", "summary_until_msg_id"})

    def clear_group_summary(self, group_id: str) -> None:
        self.clear_topic_summary(self.get_group(group_id)["topic_id"])

    def validate_member_changes(self, group_id: str, member_id: str, changes: dict[str, Any]) -> None:
        _validate_member_config(changes, "display_name", "显示名")
        if "display_name" in changes:
            name = changes["display_name"]
            if self._one(
                "SELECT id FROM group_members WHERE group_id = ? AND display_name = ? COLLATE NOCASE AND id <> ?",
                (group_id, name, member_id),
            ):
                raise ValueError(f"成员 {name} 已存在")
        if changes.keys() & {"display_name", "max_concurrency"}:
            current = self.get_member(member_id) or {}
            name = changes.get("display_name", current.get("display_name"))
            maximum = changes.get("max_concurrency", current.get("max_concurrency", 1))
            names = {name.casefold(), *(f"{name}-{slot}".casefold() for slot in range(1, maximum + 1)
                                        if maximum > 1)}
            for member in self.list_members(group_id):
                if member["id"] == member_id:
                    continue
                slots = range(1, member["max_concurrency"] + 1) if member["max_concurrency"] > 1 else ()
                other_names = {member["display_name"].casefold(),
                               *(execution_name(member, slot).casefold() for slot in slots)}
                if names & other_names:
                    raise ValueError(f"显示名或槽位点名与成员 {member['display_name']} 冲突")

    def list_member_templates(self) -> list[dict[str, Any]]:
        return self._many("SELECT * FROM member_templates ORDER BY sort_order, rowid")

    def get_member_template(self, template_id: str) -> dict[str, Any] | None:
        return self._one("SELECT * FROM member_templates WHERE id = ?", (template_id,))

    def _check_member_template_name(self, name: str, template_id: str) -> None:
        names = self.connection.execute("SELECT name FROM member_templates WHERE id <> ?", (template_id,))
        folded = name.casefold()
        if any(row["name"].casefold() == folded for row in names):
            raise ValueError(f"模版 {name} 已存在")

    def create_member_template(
        self, name: str, runner_id: str, *, model: str | None = None, thinking_level: str | None = None,
        service_tier: str | None = None, permission_mode=_UNSET_PERMISSION,
        role_prompt: str = "", is_lead: bool = False, can_edit_files: bool = True, max_concurrency: int = 1,
        avatar=None, new_id=None,
    ) -> dict[str, Any]:
        fields = {"name": name, "runner_id": runner_id, "max_concurrency": max_concurrency, "can_edit_files": can_edit_files}
        if permission_mode is not _UNSET_PERMISSION:
            fields["permission_mode"] = permission_mode
        _validate_member_config(fields, "name", "模版名称")
        template_id = new_id or uuid.uuid4().hex
        self._check_member_template_name(fields["name"], template_id)
        ts = now_ms()
        with self.connection:
            inserted = self.connection.execute(
                """INSERT INTO member_templates (id, name, runner_id, model, thinking_level, service_tier, role_prompt,
                   is_lead, can_edit_files, permission_mode, max_concurrency, avatar_json, sort_order, created_at_ms, updated_at_ms)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?,
                       (SELECT coalesce(max(sort_order), -1) + 1 FROM member_templates), ?, ?)
                   ON CONFLICT(name) DO NOTHING""",
                (template_id, fields["name"], fields["runner_id"], model, thinking_level, service_tier, role_prompt,
                 is_lead, fields["can_edit_files"], fields["permission_mode"], max_concurrency, avatars.encode(avatar) if avatar else None, ts, ts),
            )
            if not inserted.rowcount:
                raise ValueError(f"模版 {fields['name']} 已存在")
        return self.get_member_template(template_id)

    def update_member_template(self, template_id: str, *, avatar=None, **changes: Any) -> dict[str, Any]:
        if self.get_member_template(template_id) is None:
            raise KeyError(template_id)
        _validate_member_config(changes, "name", "模版名称")
        if "name" in changes:
            self._check_member_template_name(changes["name"], template_id)
        try:
            with self.connection:
                self._update("member_templates", template_id, changes, TEMPLATE_FIELDS, avatar=avatar)
        except sqlite3.IntegrityError as error:
            if str(error) != "UNIQUE constraint failed: member_templates.name":
                raise
            raise ValueError(f"模版 {changes['name']} 已存在") from error
        return self.get_member_template(template_id)

    def delete_member_template(self, template_id: str) -> None:
        with self.connection:
            deleted = self.connection.execute("DELETE FROM member_templates WHERE id = ?", (template_id,))
            if not deleted.rowcount:
                raise KeyError(template_id)

    def _invalidate_roster(self, group_id: str) -> None:
        self.connection.execute("UPDATE groups SET updated_at_ms = max(updated_at_ms + 1, ?) WHERE id = ?",
                                (now_ms(), group_id))
        self.connection.execute(
            "UPDATE topic_member_sessions SET prompt_seeded = 0 WHERE group_id = ? AND prompt_seeded = 1",
            (group_id,),
        )

    def _set_lead(self, group_id: str, member_id: str | None) -> None:
        self.connection.execute(
            "UPDATE group_members SET is_lead = 0 WHERE group_id = ? AND is_lead = 1", (group_id,),
        )
        if member_id is not None:
            self.connection.execute("UPDATE group_members SET is_lead = 1 WHERE id = ?", (member_id,))
        self.connection.execute(
            "UPDATE groups SET lead_member_id = ?, updated_at_ms = max(updated_at_ms, ?) WHERE id = ?",
            (member_id, now_ms(), group_id),
        )

    def add_member(
        self, group_id: str, display_name: str, runner_id: str,
        *, role_prompt: str = "", is_lead: bool = False, can_edit_files: bool = True, permission_mode=_UNSET_PERMISSION,
        model: str | None = None, thinking_level: str | None = None, service_tier: str | None = None,
        color_tone: str = "info", max_concurrency: int = 1, avatar=None, new_id=None,
    ) -> dict[str, Any]:
        group = self.get_group(group_id)
        if group is None:
            raise KeyError(group_id)
        member_id = new_id or uuid.uuid4().hex
        fields = {"display_name": display_name, "runner_id": runner_id,
                  "max_concurrency": max_concurrency, "can_edit_files": can_edit_files}
        if permission_mode is not _UNSET_PERMISSION:
            fields["permission_mode"] = permission_mode
        self.validate_member_changes(group_id, member_id, fields)
        fields.update(role_prompt=role_prompt, model=model, thinking_level=thinking_level, service_tier=service_tier,
                      color_tone=color_tone, is_lead=is_lead, avatar=avatar)
        with self.connection:
            self._insert_member(group_id, member_id, fields)
        return self.get_member(member_id)

    def _insert_member(self, group_id, member_id, fields):
        alias = (fields["display_name"],) if self._legacy_alias_column else ()
        self.connection.execute(
            f"""INSERT INTO group_members (id, group_id, {"alias," if alias else ""} display_name, role_prompt,
               can_edit_files, permission_mode, runner_id, model, thinking_level, service_tier, color_tone, max_concurrency,
               avatar_json, sort_order, created_at_ms)
               VALUES (?, ?, {"?," if alias else ""} ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?,
                   (SELECT coalesce(max(sort_order), -1) + 1 FROM group_members WHERE group_id = ?), ?)""",
            (member_id, group_id, *alias, fields["display_name"], fields["role_prompt"], fields["can_edit_files"], fields["permission_mode"],
             fields["runner_id"], fields["model"], fields["thinking_level"], fields["service_tier"],
             fields.get("color_tone", "info"), fields["max_concurrency"],
             avatars.encode(fields["avatar"]) if fields.get("avatar") else None, group_id, now_ms()),
        )
        if fields["is_lead"]:
            self._set_lead(group_id, member_id)
        self._invalidate_roster(group_id)

    def get_member(self, member_id: str, *, topic_id: str | None = None) -> dict[str, Any] | None:
        member = self._one(
            """SELECT m.*, coalesce(?, g.active_topic_id) AS topic_id
               FROM group_members m JOIN groups g ON g.id = m.group_id WHERE m.id = ?""",
            (topic_id, member_id),
        )
        if member is None:
            return None
        binding = self._one(
            "SELECT * FROM topic_member_sessions WHERE topic_id = ? AND member_id = ? AND slot_index = 0",
            (member["topic_id"], member_id),
        )
        return execution_member(member, binding) if binding else {**member, **EMPTY_EXECUTION}

    def _refresh_session_bindings(self) -> None:
        self.session_bindings = {
            sid: (topic_id, member_id, slot or None) for sid, topic_id, member_id, slot in self.connection.execute(
                """SELECT session_id, topic_id, member_id, slot_index FROM topic_member_sessions
                   WHERE session_id IS NOT NULL""",
            )
        }

    def member_for_session(self, session_id: str) -> dict[str, Any] | None:
        binding = self.session_bindings.get(session_id)
        if binding is None:
            return None
        topic_id, member_id, slot = binding
        return self.get_execution(member_id, slot, topic_id=topic_id)

    def list_member_instances(self, group_id=None, *, member_id=None, topic_id=None) -> list[dict[str, Any]]:
        if member_id is not None:
            group_id = self.get_member(member_id)["group_id"]
        return self._many(
            """SELECT * FROM topic_member_sessions WHERE group_id = ? AND slot_index > 0
               AND topic_id = coalesce(?, (SELECT active_topic_id FROM groups WHERE id = ?))
               AND (? IS NULL OR member_id = ?) ORDER BY slot_index""",
            (group_id, topic_id, group_id, member_id, member_id),
        )

    def get_instance_by_session(self, session_id: str) -> dict[str, Any] | None:
        return self._one("SELECT * FROM topic_member_sessions WHERE session_id = ? AND slot_index > 0", (session_id,))

    def get_execution(self, member_id: str, slot: int | None, *, topic_id: str | None = None) -> dict[str, Any] | None:
        member = self.get_member(member_id, topic_id=topic_id)
        if member is None or slot is None:
            return member
        instance = self._one(
            "SELECT * FROM topic_member_sessions WHERE topic_id = ? AND member_id = ? AND slot_index = ?",
            (member["topic_id"], member_id, slot),
        )
        return execution_member(member, instance) if instance else None

    def _insert_execution(self, member: dict, slot_index: int) -> dict[str, Any]:
        self.connection.execute(
            """INSERT INTO topic_member_sessions (id, topic_id, member_id, group_id, slot_index, created_at_ms)
               VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(topic_id, member_id, slot_index) DO NOTHING""",
            (uuid.uuid4().hex, member["topic_id"], member["id"], member["group_id"], slot_index, now_ms()),
        )
        return self._one(
            "SELECT * FROM topic_member_sessions WHERE topic_id = ? AND member_id = ? AND slot_index = ?",
            (member["topic_id"], member["id"], slot_index),
        )

    def get_or_create_instance(self, member_id: str, slot_index: int, *, topic_id=None) -> dict[str, Any]:
        member = self.get_member(member_id, topic_id=topic_id)
        if member is None or not 1 <= slot_index <= member["max_concurrency"] or member["max_concurrency"] == 1:
            raise ValueError("成员实例槽位不可用")
        with self.connection:
            return self._insert_execution(member, slot_index)

    def update_instance(self, instance_id: str, *, delivered=(), **changes: Any) -> dict[str, Any]:
        if "session_id" in changes:
            changes.update(prompt_seeded=False, identity_prompt_hash=None, delegated_thinking_level=None)
        with self.connection:
            if delivered:
                boundary = self.connection.execute(
                    "SELECT reset_boundary_json FROM topic_member_sessions WHERE id = ?", (instance_id,),
                ).fetchone()[0]
                if boundary:
                    newest, pending = json.loads(boundary)
                    remaining = [mid for mid in pending if mid not in delivered]
                    if remaining != pending:
                        changes["reset_boundary_json"] = json.dumps([newest, remaining])
            self._update("topic_member_sessions", instance_id, changes, {*EXECUTION_FIELDS, "reset_boundary_json"})
        if "session_id" in changes:
            self._refresh_session_bindings()
        return self._one("SELECT * FROM topic_member_sessions WHERE id = ?", (instance_id,))

    def update_execution(self, member: dict, **changes: Any) -> dict[str, Any]:
        with self.connection:
            if not (instance_id := member.get("instance_id")):
                instance_id = self._insert_execution(member, member.get("instance_slot") or 0)["id"]
            return execution_member(member, self.update_instance(instance_id, **changes))

    def list_members(self, group_id: str, *, topic_id: str | None = None) -> list[dict[str, Any]]:
        return [self.get_member(row["id"], topic_id=topic_id) for row in self._many(
            "SELECT id FROM group_members WHERE group_id = ? ORDER BY sort_order, rowid", (group_id,),
        )]

    def update_member(self, member_id: str, *, delegation_updates=(), avatar=None, **changes: Any) -> dict[str, Any]:
        member = self.get_member(member_id)
        if member is None:
            raise KeyError(member_id)
        self.validate_member_changes(member["group_id"], member_id, changes)
        lead = changes.pop("is_lead", None)
        lead_changed = lead is not None and lead != member["is_lead"]
        changed = {field for field in changes if changes[field] != member.get(field)}
        maximum = changes.get("max_concurrency", member["max_concurrency"])
        execution_changes = {key: changes.pop(key) for key in EXECUTION_FIELDS if key in changes}
        with self.connection:
            if execution_changes:
                self.update_execution(member, **execution_changes)
            if maximum == 1 < member["max_concurrency"]:
                self.connection.execute("DELETE FROM topic_member_sessions WHERE member_id = ? AND slot_index != 1",
                                        (member_id,))
                self.connection.execute("UPDATE topic_member_sessions SET slot_index = 0 WHERE member_id = ?",
                                        (member_id,))
            elif member["max_concurrency"] == 1 < maximum:
                self.connection.execute("UPDATE topic_member_sessions SET slot_index = 1 WHERE member_id = ?",
                                        (member_id,))
            elif maximum < member["max_concurrency"]:
                self.connection.execute("DELETE FROM topic_member_sessions WHERE member_id = ? AND slot_index > ?",
                                        (member_id, maximum))
            if changed & {"runner_id", "model"}:
                self.connection.execute(
                    """UPDATE topic_member_sessions SET session_id = NULL, last_seen_msg_id = 0,
                       prompt_seeded = 0, identity_prompt_hash = NULL, delegated_thinking_level = NULL
                       WHERE member_id = ?""", (member_id,),
                )
            elif changed & ((MEMBER_CONFIG_FIELDS - {"max_concurrency", "service_tier"}) | {"display_name"}):
                self.connection.execute(
                    "UPDATE topic_member_sessions SET prompt_seeded = 0, identity_prompt_hash = NULL WHERE member_id = ?",
                    (member_id,),
                )
            self.connection.executemany(
                "UPDATE topic_member_sessions SET delegated_thinking_level = ? WHERE id = ?",
                delegation_updates,
            )
            if self._legacy_alias_column and "display_name" in changes:
                changes["alias"] = changes["display_name"]
            self._update("group_members", member_id, changes,
                         (MEMBER_FIELDS - set(EXECUTION_FIELDS)) | {"alias"}, avatar=avatar)
            if lead_changed:
                self._set_lead(member["group_id"], member_id if lead else None)
            if lead_changed or changed & {"display_name", "sort_order", "model", "thinking_level"}:
                self._invalidate_roster(member["group_id"])
        if changed & {"session_id", "max_concurrency", "runner_id", "model", "thinking_level"}:
            self._refresh_session_bindings()
        return self.get_member(member_id)

    def remove_member(self, member_id: str) -> dict[str, Any]:
        member = self.get_member(member_id)
        if member is None:
            raise KeyError(member_id)
        with self.connection:
            for run in self.list_runs(member["group_id"], OPEN_RUNS):
                pending = [entry for entry in run["pending_queue"] if entry["member_id"] != member_id]
                if pending != run["pending_queue"]:
                    self._update("relay_runs", run["id"], {"pending_queue": pending}, RUN_FIELDS)
            self.connection.execute("DELETE FROM group_members WHERE id = ?", (member_id,))
            self._invalidate_roster(member["group_id"])
        self._refresh_session_bindings()
        return member

    def latest_message_id(self, topic_id: str) -> int:
        return self.connection.execute(
            "SELECT coalesce(max(id), 0) FROM group_messages WHERE hidden = 0 AND topic_id = ?", (topic_id,),
        ).fetchone()[0]

    def streaming_message_ids(self, topic_id: str) -> list[int]:
        return [row[0] for row in self.connection.execute(
            "SELECT id FROM group_messages WHERE hidden = 0 AND topic_id = ? AND status = 'streaming'", (topic_id,),
        )]

    def clear_member_sessions(self, group_id, topic_id, targets):
        newest = self.latest_message_id(topic_id)
        # 定向任务可能已把游标推过仍在生成的轮转消息。
        pending = self.streaming_message_ids(topic_id)
        boundary = json.dumps([newest, pending]) if pending else None
        with self.connection:
            self.connection.executemany(
                """UPDATE topic_member_sessions SET session_id = NULL, prompt_seeded = 0,
                   identity_prompt_hash = NULL, delegated_thinking_level = NULL,
                   last_seen_msg_id = ?, skip_history_restore = 1, reset_boundary_json = ?
                   WHERE group_id = ? AND topic_id = ? AND member_id = ? AND slot_index = ?""",
                [(cursor, boundary, group_id, topic_id, mid, slot or 0)
                 for mid, slot, cursor in targets],
            )
        self._refresh_session_bindings()

    def reset_member_session(
        self, member_id: str, summary: str, summary_until_msg_id: int, instance_slot: int | None = None,
        *, topic_id: str | None = None,
    ) -> dict[str, Any]:
        member = self.get_execution(member_id, instance_slot, topic_id=topic_id)
        if member is None:
            raise KeyError(member_id)
        with self.connection:
            self.connection.execute(
                """UPDATE group_topics SET summary = ?, summary_until_msg_id = ?, updated_at_ms = ?
                   WHERE id = ? AND summary_until_msg_id <= ?""",
                (summary, summary_until_msg_id, now_ms(), member["topic_id"], summary_until_msg_id),
            )
            return self.update_execution(member, session_id=None, last_seen_msg_id=summary_until_msg_id)

    def reset_instance_session(self, member_id: str, slot_index: int, summary: str, summary_until_msg_id: int):
        return self.reset_member_session(member_id, summary, summary_until_msg_id, slot_index)

    def message_subtitle(self, topic_id: str, member_name: str) -> str:
        return self.connection.execute(
            f"""SELECT {SESSION_LABEL_PREFIX} || ? FROM group_topics t JOIN groups g ON g.id = t.group_id
                WHERE t.id = ?""", (member_name, topic_id),
        ).fetchone()[0].strip()

    def session_tags(self) -> dict[str, dict[str, str | bool]]:
        return {
            row["session_id"]: {
                "group_id": row["group_id"], "topic_id": row["topic_id"],
                "label": row["label"], "is_lead": bool(row["is_lead"]),
            }
            for row in self.connection.execute(
                f"""SELECT s.session_id, s.group_id, s.topic_id,
                          g.lead_member_id IS NOT NULL AND g.lead_member_id = s.member_id AS is_lead,
                          {SESSION_LABEL_PREFIX} || m.display_name ||
                          CASE WHEN s.slot_index > 0 THEN '-' || s.slot_index ELSE '' END AS label
                   FROM topic_member_sessions s JOIN groups g ON g.id = s.group_id
                   JOIN group_members m ON m.id = s.member_id JOIN group_topics t ON t.id = s.topic_id
                   WHERE s.session_id IS NOT NULL AND g.archived = 0""",
            )
        }

    def active_group_session_ids(self, group_id: str, *, topic_id: str | None = None) -> set[str]:
        return {
            row["session_id"] for row in self.connection.execute(
                """SELECT session_id FROM topic_member_sessions
                   WHERE group_id = ? AND session_id IS NOT NULL AND (? IS NULL OR topic_id = ?)""",
                (group_id, topic_id, topic_id),
            )
        }

    def topic_scope(self, group_id: str, topic_id: str) -> tuple[list[str], list[str]]:
        sessions = self.active_group_session_ids(group_id, topic_id=topic_id)
        sessions.update(row[0] for row in self.connection.execute(
            """SELECT DISTINCT session_id FROM group_messages
               WHERE group_id = ? AND topic_id = ? AND session_id IS NOT NULL""", (group_id, topic_id),
        ))
        paths = {}
        directory = self._data_path("attachments").resolve()
        for row in self.connection.execute(
            """SELECT images_json FROM group_messages
               WHERE group_id = ? AND topic_id = ? AND images_json != '[]' ORDER BY id DESC""",
            (group_id, topic_id),
        ):
            for image in json.loads(row[0]):
                path = Path(image["path"]).resolve()
                if path.parent == directory and path.is_file():
                    paths[str(path)] = None
                    if len(paths) == 256:
                        return sorted(sessions), list(paths)
        return sorted(sessions), list(paths)

    def group_session_ids(self, group_id: str) -> set[str]:
        return self.active_group_session_ids(group_id) | {
            row["session_id"] for row in self.connection.execute(
                """SELECT DISTINCT session_id FROM group_messages
                   WHERE group_id = ? AND session_id IS NOT NULL""",
                (group_id,),
            )
        }

    def _persist_images(self, images: list[dict], cleanup: ExitStack) -> list[dict]:
        if not images:
            return []
        directory = self._data_path("attachments")
        saved = []
        for image in images:
            media_type = image["media_type"]
            extension = IMAGE_EXTENSIONS.get(media_type)
            if extension is None:
                raise ValueError("不支持此图片格式")
            try:
                if "data_base64" in image:
                    data = base64.b64decode(image["data_base64"], validate=True)
                elif image.get("path"):
                    with Path(image["path"]).open("rb") as source:
                        data = source.read(MAX_IMAGE_BYTES + 1)
                else:
                    raise ValueError("缺少图片数据")
            except OSError as error:
                raise ValueError("无法读取图片") from error
            except ValueError as error:
                raise ValueError("图片数据无效") from error
            if not 0 < len(data) <= MAX_IMAGE_BYTES:
                raise ValueError("单张图片大小必须在 1 字节至 20 MiB 之间")
            path = directory / (uuid.uuid4().hex + extension)
            try:
                directory.mkdir(parents=True, exist_ok=True)
                cleanup.callback(path.unlink, missing_ok=True)
                path.write_bytes(data)
            except OSError as error:
                raise ValueError("无法保存图片") from error
            saved.append({
                "path": str(path), "media_type": media_type,
                **{key: image[key] for key in ("filename", "width", "height") if image.get(key) is not None},
            })
        return saved

    def append_message(
        self, group_id: str, sender_type: str, sender_name: str, content: str = "",
        *, sender_id: str | None = None, relay_run_id: str | None = None,
        mentions: tuple | list = (), reply_to_msg_id: int | None = None,
        request_id: str | None = None, session_id: str | None = None,
        status: str = "completed", tool_hint: str | None = None, thinking_level: str | None = None,
        instance_slot: int | None = None, images: list[dict] | None = None, topic_id: str | None = None,
        derive_title: bool = True, directed_name: str | None = None, directed_start: int | None = None,
    ) -> dict[str, Any]:
        run = self.get_run(relay_run_id) if relay_run_id else None
        topic_id = self.get_group(group_id, topic_id or (run and run["topic_id"]))["topic_id"]
        if run and run["topic_id"] != topic_id:
            raise ValueError("接力不在当前话题中")
        if reply_to_msg_id is not None:
            reply_to = self.get_message(reply_to_msg_id)
            if reply_to is None or reply_to["topic_id"] != topic_id:
                raise ValueError("引用的消息不在当前话题中")
        ts = now_ms()
        with ExitStack() as cleanup:
            attachments = self._persist_images(images or [], cleanup)
            with self.connection:
                result = self.connection.execute(
                    """INSERT INTO group_messages (group_id, topic_id, relay_run_id, sender_type, sender_id, sender_name,
                       content, mentions_json, images_json, reply_to_msg_id, request_id, session_id, status, tool_hint,
                       thinking_level, instance_slot, directed_name, directed_start, created_at_ms, updated_at_ms)
                       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)""",
                    (group_id, topic_id, relay_run_id, sender_type, sender_id, sender_name, content,
                     json.dumps(mentions, ensure_ascii=False), json.dumps(attachments, ensure_ascii=False),
                     reply_to_msg_id, request_id, session_id, status, tool_hint, thinking_level, instance_slot,
                     directed_name, directed_start, ts, ts),
                )
                if sender_type in {"user", "bot"}:
                    title = self._title_from_message(content, mentions) if derive_title else ""
                    self.connection.execute(
                        """UPDATE group_topics SET title = coalesce(nullif(?, ''), title), title_auto = 0
                           WHERE id = ? AND title_auto = 1""", (title, topic_id),
                    )
                self.connection.execute("UPDATE group_topics SET updated_at_ms = ? WHERE id = ?", (ts, topic_id))
                self.connection.execute("UPDATE groups SET updated_at_ms = max(updated_at_ms + 1, ?) WHERE id = ?", (ts, group_id))
            cleanup.pop_all()
        return self.get_message(result.lastrowid)

    def split_steer_segment(
        self, msg_id: int, old_segment: int, *, is_empty: bool, reply_to_msg_id: int | None,
        directed_name: str | None = None, directed_start: int | None = None,
    ) -> int:
        ts = now_ms()
        # 增量随封口一起提交，事务失败时仍留在缓冲区。
        with self.connection as db:
            db.execute(
                """UPDATE group_messages SET content = content || ?, status = 'completed', tool_hint = NULL,
                   turn_segment = ?, steer_continued = 1, hidden = ?, updated_at_ms = ? WHERE id = ?""",
                ("".join(self._message_deltas.get(msg_id, ())), old_segment, is_empty, ts, msg_id),
            )
            result = db.execute(
                """INSERT INTO group_messages (group_id, topic_id, relay_run_id, sender_type, sender_id, sender_name,
                       content, reply_to_msg_id, request_id, session_id, status, thinking_level, instance_slot,
                       directed_name, directed_start, turn_segment, steered_from_msg_id, created_at_ms, updated_at_ms)
                   SELECT group_id, topic_id, relay_run_id, sender_type, sender_id, sender_name,
                       '', ?, request_id, session_id, 'streaming', thinking_level, instance_slot,
                       ?, ?, ?, id, ?, ? FROM group_messages WHERE id = ?""",
                (reply_to_msg_id, directed_name, directed_start, old_segment + 1, ts, ts, msg_id),
            )
            db.execute("UPDATE group_topics SET updated_at_ms = ? WHERE id = (SELECT topic_id FROM group_messages WHERE id = ?)",
                       (ts, msg_id))
        self._message_deltas.pop(msg_id, None)
        return result.lastrowid

    def visible_message(self, msg_id: int) -> dict[str, Any] | None:
        message = self.get_message(msg_id)
        if not message or not message["hidden"]:
            return message
        next_id = self.connection.execute(
            """SELECT id FROM group_messages WHERE topic_id = ? AND session_id = ? AND request_id = ?
               AND hidden = 0 AND id > ? ORDER BY id LIMIT 1""",
            (message["topic_id"], message["session_id"], message["request_id"], msg_id),
        ).fetchone()
        return self.get_message(next_id[0]) if next_id else None

    def get_message(self, msg_id: int) -> dict[str, Any] | None:
        message = self._one("SELECT * FROM group_messages WHERE id = ?", (msg_id,))
        return self._message_with_deltas(message) if message is not None else None

    def _message_with_deltas(self, message: dict[str, Any]) -> dict[str, Any]:
        if deltas := self._message_deltas.get(message["id"]):
            message["content"] += "".join(deltas)
        return message

    def append_message_delta(self, msg_id: int, text: str) -> None:
        self._message_deltas.setdefault(msg_id, []).append(text)

    def flush_message_deltas(self, msg_id: int | None = None) -> None:
        if not self._message_deltas or (msg_id is not None and msg_id not in self._message_deltas):
            return
        pending = self._message_deltas if msg_id is None else {msg_id: self._message_deltas[msg_id]}
        with self.connection:
            ts = now_ms()
            self.connection.executemany(
                "UPDATE group_messages SET content = content || ?, updated_at_ms = ? WHERE id = ?",
                (("".join(deltas), ts, message_id) for message_id, deltas in pending.items()),
            )
        if msg_id is None:
            self._message_deltas.clear()
        else:
            del self._message_deltas[msg_id]

    def has_previous_session(self, topic_id: str, member_id: str, slot: int | None, session_id: str) -> bool:
        return self._one(
            """SELECT 1 FROM group_messages WHERE topic_id = ? AND sender_type = 'member' AND sender_id = ?
               AND max(coalesce(instance_slot, 0), 1) = ?
               AND session_id IS NOT NULL AND session_id != ? LIMIT 1""",
            (topic_id, member_id, slot or 1, session_id),
        ) is not None

    def historical_dispatches(self, topic_id: str, member_id: str, slot: int | None, message_ids: tuple) -> list:
        placeholders = ", ".join("?" for _ in message_ids)
        return self._many(
            f"""SELECT reply_to_msg_id, directed_name, directed_start FROM group_messages
                WHERE topic_id = ? AND sender_type = 'member' AND sender_id = ?
                AND max(coalesce(instance_slot, 0), 1) = ? AND reply_to_msg_id IN ({placeholders})
                ORDER BY id""",
            (topic_id, member_id, slot or 1, *message_ids),
        )

    def list_messages(
        self, group_id: str, after_id: int = 0, before_id: int | None = None,
        limit: int | None = None, latest: bool = False, sender_name: str | None = None,
        include_streaming: bool = True, *, completed_dialogue: bool = False, topic_id: str | None = None,
    ) -> list[dict[str, Any]]:
        sql = "SELECT * FROM group_messages WHERE hidden = 0 AND group_id = ? AND id > ?"
        params: list[Any] = [group_id, after_id]
        if topic_id is not None:
            sql += " AND topic_id = ?"
            params.append(topic_id)
        if before_id is not None:
            sql += " AND id < ?"
            params.append(before_id)
        if not include_streaming:
            sql += " AND status != 'streaming'"
        if sender_name is not None and sender_name.strip():
            sql += " AND sender_name = ? COLLATE NOCASE"
            params.append(sender_name.strip())
        if completed_dialogue:
            sql += " AND status = 'completed' AND sender_type != 'system'"
        sql += " ORDER BY id DESC" if latest else " ORDER BY id"
        if limit is not None:
            sql += " LIMIT ?"
            params.append(limit)
        messages = [self._message_with_deltas(message) for message in self._many(sql, tuple(params))]
        return messages[::-1] if latest else messages

    def list_streaming_messages(self, group_id: str, *, topic_id: str | None = None) -> list[dict[str, Any]]:
        sql = "SELECT * FROM group_messages WHERE hidden = 0 AND group_id = ? AND status = 'streaming'"
        params = (group_id,)
        if topic_id is not None:
            sql += " AND topic_id = ?"
            params += (topic_id,)
        return [self._message_with_deltas(row) for row in self._many(sql + " ORDER BY id", params)]

    def member_speeches(self, topic_id, member_id, slot, *, limit=50):
        where = "hidden = 0 AND topic_id = ? AND sender_type = 'member' AND sender_id = ?"
        params = (topic_id, member_id)
        if slot is not None:
            where += " AND instance_slot = ?"
            params += (slot,)
        total = self.connection.execute(f"SELECT count(*) FROM group_messages WHERE {where}", params).fetchone()[0]
        rows = self._many(
            f"""SELECT id, sender_name, instance_slot, created_at_ms, substr(content, 1, 120) AS content,
                       images_json != '[]' AS has_images
                FROM group_messages WHERE {where} ORDER BY id DESC LIMIT ?""",
            (*params, limit),
        )
        return [self._message_with_deltas(row) for row in reversed(rows)], total

    def collaboration_events(self, topic_id):
        # 图谱跨消息分页，只读接力关系和状态，不加载整段历史正文或附件。
        return self._many(
            """SELECT m.id, m.relay_run_id, m.sender_type, m.sender_id, m.sender_name, m.instance_slot,
                      m.created_at_ms, m.mentions_json, m.status, m.session_id,
                      r.sender_id AS reply_member, r.instance_slot AS reply_slot
               FROM group_messages m
               LEFT JOIN group_messages r ON r.hidden = 0 AND r.id = m.reply_to_msg_id AND r.sender_type = 'member'
               WHERE m.hidden = 0 AND m.topic_id = ? AND m.sender_type != 'system' ORDER BY m.id""",
            (topic_id,),
        )

    def latest_track_messages(
        self, group_id: str, *, after_id: int = 0, topic_id: str | None = None,
    ) -> dict[str, dict[str, Any]]:
        rows = self._many(
            """SELECT m.* FROM group_messages m
               JOIN (
                   SELECT sender_id, instance_slot, MAX(id) AS max_id
                   FROM group_messages
                   WHERE hidden = 0 AND group_id = ? AND id > ? AND sender_type = 'member' AND sender_id IS NOT NULL
                   AND (? IS NULL OR topic_id = ?)
                   GROUP BY sender_id, instance_slot
               ) latest ON m.id = latest.max_id
               ORDER BY m.id DESC""",
            (group_id, after_id, topic_id, topic_id),
        )
        return {
            execution_key(row["sender_id"], row["instance_slot"]): row
            for row in rows
        }

    def list_track_messages(
        self, group_id: str, member_id: str, instance_slot: int | None = None, *,
        after_id: int = 0, before_id: int | None = None, limit: int | None = None, latest: bool = True,
    ) -> tuple[list[dict[str, Any]], int]:
        where = (
            "hidden = 0 AND group_id = ? AND id > ? AND ("
            "(sender_type = 'member' AND sender_id = ? AND instance_slot IS ?)"
            " OR id IN ("
            "SELECT reply_to_msg_id FROM group_messages "
            "WHERE hidden = 0 AND group_id = ? AND id > ? AND sender_type = 'member' AND sender_id = ? "
            "AND instance_slot IS ? AND reply_to_msg_id IS NOT NULL"
            "))"
        )
        base_params: list[Any] = [
            group_id, after_id, member_id, instance_slot,
            group_id, after_id, member_id, instance_slot,
        ]
        sql = f"SELECT * FROM group_messages WHERE {where}"
        params = list(base_params)
        if before_id is not None:
            sql += " AND id < ?"
            params.append(before_id)
        sql += " ORDER BY id DESC" if latest else " ORDER BY id ASC"
        if limit is not None:
            sql += " LIMIT ?"
            params.append(limit)
        messages = self._many(sql, tuple(params))
        if latest:
            messages = messages[::-1]
        oldest_id = messages[0]["id"] if messages else before_id
        earlier = 0
        if oldest_id is not None:
            earlier = self.connection.execute(
                f"SELECT count(*) FROM group_messages WHERE {where} AND id < ?",
                (*base_params, oldest_id),
            ).fetchone()[0]
        return messages, earlier

    def count_messages(
        self, group_id: str, *, after_id: int = 0, before_id: int | None = None,
        include_system: bool = True, topic_id: str | None = None,
    ) -> int:
        sql = "SELECT count(*) FROM group_messages WHERE hidden = 0 AND group_id = ? AND id > ?"
        params: list[Any] = [group_id, after_id]
        if topic_id is not None:
            sql += " AND topic_id = ?"
            params.append(topic_id)
        if before_id is not None:
            sql += " AND id < ?"
            params.append(before_id)
        if not include_system:
            sql += " AND sender_type != 'system'"
        return self.connection.execute(sql, tuple(params)).fetchone()[0]

    def topic_summary(self, topic: dict) -> dict[str, Any]:
        stats = self.connection.execute(
            """SELECT count(*), min(created_at_ms) FROM group_messages
               WHERE hidden = 0 AND topic_id = ? AND sender_type != 'system'""",
            (topic["id"],),
        ).fetchone()
        first = self._one(
            """SELECT * FROM group_messages WHERE hidden = 0 AND topic_id = ? AND sender_type != 'system'
               AND (length(trim(content, char(9) || char(10) || char(13) || ' ')) > 0 OR images_json != '[]')
               ORDER BY id LIMIT 1""",
            (topic["id"],),
        )
        return {**topic, "message_count": stats[0], "date_ms": stats[1] or topic["created_at_ms"], "first": first}

    def history_member_names(self, group_id: str) -> list[str]:
        return [row[0] for row in self.connection.execute(
            """SELECT DISTINCT sender_name FROM group_messages
               WHERE hidden = 0 AND group_id = ? AND sender_type = 'member' AND sender_name != ''
               ORDER BY sender_name COLLATE NOCASE""",
            (group_id,),
        )]

    def matching_messages(self, group_id, query, *, sender_name=None, sender_type=None, topic_id=None):
        terms = query.casefold().split()
        sender_name = sender_name.strip() if sender_name else None
        sql = """SELECT * FROM group_messages
                 WHERE hidden = 0 AND group_id = ? AND sender_type != 'system' AND status != 'streaming'"""
        params: list[Any] = [group_id]
        if sender_name:
            sql += " AND sender_name = ? COLLATE NOCASE"
            params.append(sender_name)
        if sender_type is not None:
            sql += " AND sender_type = ?"
            params.append(sender_type)
        if topic_id is not None:
            sql += " AND topic_id = ?"
            params.append(topic_id)
        sql += " ORDER BY id DESC"
        for row in self.connection.execute(sql, tuple(params)):
            message = _record(row)
            haystack = f"{message['sender_name']}\n{message_text(message)}".casefold()
            if all(term in haystack for term in terms):
                yield message

    def search_messages(
        self, group_id: str, query: str, *, sender_name: str | None = None,
        sender_type: str | None = None, limit: int = 10, offset: int = 0, topic_id: str | None = None,
    ) -> tuple[list[dict[str, Any]], int]:
        if not query.strip() and not (sender_type or (sender_name or "").strip()):
            return [], 0
        topics = {topic["id"]: (ordinal, topic) for ordinal, topic in enumerate(self.list_topics(group_id), 1)}
        matched: list[dict[str, Any]] = []
        total = 0
        for message in self.matching_messages(
            group_id, query, sender_name=sender_name, sender_type=sender_type, topic_id=topic_id,
        ):
            if offset <= total < offset + limit:
                ordinal, topic = topics[message["topic_id"]]
                matched.append({**message, "topic_ordinal": ordinal, "topic_label": topic["title"]})
            total += 1
        matched.reverse()
        return matched, total

    def run_context_messages(
        self, group_id: str, relay_run_id: str, member_id: str, after_id: int, instance_slot: int | None = None,
    ) -> list[dict[str, Any]]:
        row = self.connection.execute(
            """SELECT reset_boundary_json FROM topic_member_sessions
               WHERE topic_id = (SELECT topic_id FROM relay_runs WHERE id = ?) AND member_id = ? AND slot_index = ?""",
            (relay_run_id, member_id, instance_slot or 0),
        ).fetchone()
        newest, pending = json.loads(row[0]) if row and row[0] else (0, [])
        # 普通历史从重置边界和游标中较新的一处开始，待补发消息独立于游标。
        late = f" OR id IN ({','.join('?' for _ in pending)})" if pending else ""
        return self._many(
            f"""SELECT * FROM group_messages WHERE hidden = 0 AND group_id = ? AND relay_run_id = ? AND (id > ?{late})
                AND status = 'completed' AND NOT (sender_type = 'member' AND sender_id IS ? AND instance_slot IS ?)
                ORDER BY id""",
            (group_id, relay_run_id, max(after_id, newest), *pending, member_id, instance_slot),
        )

    def unread_run_messages(self, run: dict, lead_id: str) -> list[dict[str, Any]]:
        delivered = set(run["lead_delivered"])
        # 只有末段成功才纳入封口段。隐藏的中间段仍可关联上一条已接受的插话。
        rows = self._many(
            """SELECT * FROM group_messages WHERE group_id = ? AND relay_run_id = ?
               AND status = 'completed' AND NOT (sender_type = 'member' AND sender_id IS ?)
               ORDER BY id""",
            (run["group_id"], run["id"], lead_id),
        )
        completed = {(m["session_id"], m["request_id"]) for m in rows if not m["steer_continued"]}
        messages = {}
        for message in rows:
            if message["steer_continued"] and (message["session_id"], message["request_id"]) not in completed:
                continue
            if not message["hidden"] and message["id"] not in delivered:
                messages[message["id"]] = message
            ref_id = message["reply_to_msg_id"]
            if message["steered_from_msg_id"] and ref_id and ref_id not in delivered and ref_id not in messages:
                ref = self.get_message(ref_id)
                if ref and not ref["hidden"] and ref["content"].strip() and ref["sender_id"] != lead_id:
                    # 跨接力仅带入文字，按当前接力记录 Lead 已读。
                    messages[ref_id] = {**ref, "images": [], "quoted": True, "relay_run_id": run["id"]}
        return [messages[key] for key in sorted(messages)]

    def context_messages(
        self, group_id: str, member_id: str, after_id: int, *, topic_id: str | None = None,
    ) -> list[dict[str, Any]]:
        return self._many(
            """SELECT * FROM group_messages WHERE hidden = 0 AND group_id = ? AND id > ? AND status = 'completed'
               AND NOT (sender_type = 'system' AND sender_name = '上下文重置')
               AND NOT (sender_type = 'member' AND sender_id IS ?)
               AND topic_id = coalesce(?, (SELECT active_topic_id FROM groups WHERE id = ?)) ORDER BY id""",
            (group_id, after_id, member_id, topic_id, group_id),
        )

    def context_watermark(
        self, group_id: str, member_id: str, max_id: int, instance_slot: int | None = None, *, topic_id=None,
    ) -> int:
        row = self.connection.execute(
            """SELECT min(id) FROM group_messages WHERE hidden = 0 AND group_id = ? AND id <= ?
               AND status = 'streaming' AND NOT (sender_type = 'member' AND sender_id IS ? AND instance_slot IS ?)
               AND topic_id = coalesce(?, (SELECT active_topic_id FROM groups WHERE id = ?))""",
            (group_id, max_id, member_id, instance_slot, topic_id, group_id),
        ).fetchone()
        return max_id if row[0] is None else row[0] - 1

    def update_message(self, msg_id: int, **changes: Any) -> dict[str, Any]:
        with self.connection:
            self._update("group_messages", msg_id, changes, MESSAGE_FIELDS)
            message = self.get_message(msg_id)
        if message is None:
            raise KeyError(msg_id)
        return message

    def create_run(
        self, group_id: str, trigger_msg_id: int, mode: str,
        pending_queue: tuple | list = (),
    ) -> dict[str, Any]:
        message = self.get_message(trigger_msg_id)
        if message is None or message["group_id"] != group_id:
            raise ValueError("触发接力的消息不在当前群聊中")
        run_id = uuid.uuid4().hex
        ts = now_ms()
        legacy = "relay_runs" in self._legacy_hops_tables
        with self.connection:
            self.connection.execute(
                f"""INSERT INTO relay_runs (id, group_id, topic_id, trigger_msg_id, mode,
                   pending_queue_json, status, created_at_ms, updated_at_ms{", max_hops" if legacy else ""})
                   VALUES (?, ?, ?, ?, ?, ?, 'active', ?, ?{", 4" if legacy else ""})""",
                (run_id, group_id, message["topic_id"], trigger_msg_id, mode, json.dumps(pending_queue, ensure_ascii=False), ts, ts),
            )
        return self.get_run(run_id)

    def get_run(self, run_id: str) -> dict[str, Any] | None:
        return self._one("SELECT * FROM relay_runs WHERE id = ?", (run_id,))

    def list_runs(self, group_id: str | None = None, statuses: tuple | list = (), *, topic_id: str | None = None) -> list[dict[str, Any]]:
        sql = "SELECT * FROM relay_runs WHERE 1"
        params = []
        if group_id is not None:
            sql += " AND group_id = ?"
            params.append(group_id)
        if topic_id is not None:
            sql += " AND topic_id = ?"
            params.append(topic_id)
        if statuses:
            sql += " AND status IN (" + ", ".join("?" for _ in statuses) + ")"
            params.extend(statuses)
        return self._many(sql + " ORDER BY created_at_ms, rowid", tuple(params))

    def update_run(self, run_id: str, **changes: Any) -> dict[str, Any]:
        with self.connection:
            self._update("relay_runs", run_id, changes, RUN_FIELDS)
            run = self.get_run(run_id)
        if run is None:
            raise KeyError(run_id)
        return run

    def add_topic_unread(self, topic_id: str) -> None:
        with self.connection:
            self.connection.execute("UPDATE group_topics SET unread_count = unread_count + 1 WHERE id = ?", (topic_id,))

    def mark_topic_read(self, topic_id: str) -> None:
        with self.connection:
            self.connection.execute("UPDATE group_topics SET unread_count = 0 WHERE id = ?", (topic_id,))

    def add_unread(self, group_id: str) -> None:
        self.add_topic_unread(self.get_group(group_id)["topic_id"])

    def mark_read(self, group_id: str) -> None:
        self.mark_topic_read(self.get_group(group_id)["topic_id"])

    def recover(self) -> None:
        ts = now_ms()
        with self.connection:
            self.connection.execute(
                """UPDATE group_messages SET status = 'failed', tool_hint = NULL, updated_at_ms = ?
                   WHERE status = 'streaming'""", (ts,),
            )
            self.connection.execute(
                """UPDATE relay_runs SET status = 'stopped', pending_queue_json = '[]', updated_at_ms = ?
                   WHERE status NOT IN ('completed', 'stopped')""", (ts,),
            )
