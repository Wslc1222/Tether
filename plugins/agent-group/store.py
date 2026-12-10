"""群聊公共消息、成员和接力状态的本地存储。"""

from __future__ import annotations

import base64
import json
import sqlite3
import time
import uuid
from contextlib import ExitStack
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import Any


JSON_COLUMNS = {
    "mentions": "mentions_json",
    "images": "images_json",
    "pending_queue": "pending_queue_json",
    "lead_delivered": "lead_delivered_json",
    "return_results": "return_results_json",
}
IMAGE_EXTENSIONS = {"image/png": ".png", "image/jpeg": ".jpg", "image/gif": ".gif", "image/webp": ".webp"}
MAX_IMAGE_BYTES = 20 * 1024 * 1024
GROUP_FIELDS = {"name", "workspace_id", "description", "archived"}
MEMBER_SELECTION_FIELDS = ("runner_id", "model", "thinking_level", "service_tier")
MEMBER_PERMISSION_MODES = (None, "read_only", "cli_default", "auto_execute", "full_access")
_UNSET_PERMISSION = object()
MEMBER_CONFIG_FIELDS = {
    *MEMBER_SELECTION_FIELDS, "role_prompt", "is_lead", "permission_mode", "max_concurrency",
}
TEMPLATE_FIELDS = MEMBER_CONFIG_FIELDS | {"name", "sort_order", "can_edit_files"}
EXECUTION_FIELDS = ("session_id", "last_seen_msg_id", "prompt_seeded", "identity_prompt_hash", "delegated_thinking_level")
MEMBER_FIELDS = MEMBER_CONFIG_FIELDS | {
    *EXECUTION_FIELDS, "display_name", "color_tone", "can_edit_files", "sort_order",
}
MESSAGE_FIELDS = {
    "content", "mentions", "relay_run_id", "request_id", "session_id", "status", "tool_hint", "thinking_level",
}
RUN_FIELDS = {"pending_queue", "status", "watchdog_wakeups", "auto_returns", "lead_delivered", "return_results"}
OPEN_RUNS = ("active", "paused_by_control")

SCHEMA = """
CREATE TABLE IF NOT EXISTS groups (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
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
    sender_type TEXT NOT NULL CHECK(sender_type IN ('user', 'member', 'brain', 'system')),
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
"""


def now_ms() -> int:
    return time.time_ns() // 1_000_000


def execution_key(member_id: str, slot: int | None = None) -> str:
    return member_id if slot is None else f"{member_id}#{slot}"


def execution_name(member: dict, slot: int | None = None) -> str:
    return member["display_name"] if slot is None else f"{member['display_name']}-{slot}"


def execution_member(member: dict, instance: dict) -> dict:
    return {
        **member, **{key: instance[key] for key in EXECUTION_FIELDS},
        "instance_slot": instance["slot_index"], "instance_id": instance["id"],
    }


def same_member_selection(form: dict, saved: dict | None) -> bool:
    return saved is not None and all(form[key] == saved[key] for key in MEMBER_SELECTION_FIELDS)


def message_text(message: dict[str, Any]) -> str:
    return "\n".join(part for part in (
        message["content"],
        *(f"[图片: {image.get('filename') or '附件'}] {image['path']}" for image in message.get("images", ())),
    ) if part)


def _record(row: sqlite3.Row) -> dict[str, Any]:
    record = {
        key: row[key] for key in row.keys()
        if key not in {"alias", "max_hops", "hops_used", "recent_speakers_json"}
    }
    for name, column in JSON_COLUMNS.items():
        if column in record:
            record[name] = json.loads(record.pop(column))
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
        self.connection.execute("PRAGMA foreign_keys = ON")
        self.connection.executescript(SCHEMA)
        for table, column, column_type in (
            ("group_messages", "thinking_level", "TEXT"),
            ("group_messages", "instance_slot", "INTEGER"),
            ("group_messages", "images_json", "TEXT NOT NULL DEFAULT '[]'"),
            ("group_members", "identity_prompt_hash", "TEXT"),
            ("group_members", "delegated_thinking_level", "TEXT"),
            ("member_instances", "delegated_thinking_level", "TEXT"),
            ("group_members", "max_concurrency", "INTEGER NOT NULL DEFAULT 1"),
            ("group_members", "service_tier", "TEXT"),
            ("member_templates", "service_tier", "TEXT"),
            ("groups", "topic_start_msg_id", "INTEGER NOT NULL DEFAULT 0"),
            ("relay_runs", "watchdog_wakeups", "INTEGER NOT NULL DEFAULT 0"),
            ("relay_runs", "auto_returns", "INTEGER NOT NULL DEFAULT 0"),
            ("relay_runs", "lead_delivered_json", "TEXT NOT NULL DEFAULT '[]'"),
            ("relay_runs", "return_results_json", "TEXT NOT NULL DEFAULT '[]'"),
        ):
            if not any(row["name"] == column for row in self.connection.execute(f"PRAGMA table_info({table})")):
                self.connection.execute(f"ALTER TABLE {table} ADD COLUMN {column} {column_type}")
        with self.connection:
            self.connection.execute("BEGIN")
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
        self._refresh_session_bindings()
        self._message_deltas: dict[int, list[str]] = {}

    def close(self) -> None:
        self.flush_message_deltas()
        self.connection.close()
        if self._temporary_data is not None:
            self._temporary_data.cleanup()

    def _one(self, sql: str, params: tuple) -> dict[str, Any] | None:
        row = self.connection.execute(sql, params).fetchone()
        return _record(row) if row is not None else None

    def _many(self, sql: str, params: tuple = ()) -> list[dict[str, Any]]:
        return [_record(row) for row in self.connection.execute(sql, params)]

    def _update(
        self, table: str, row_id: str | int, changes: dict[str, Any], allowed: set[str],
    ) -> None:
        if not changes.keys() <= allowed:
            raise ValueError("包含无法修改的字段")
        fields = {
            JSON_COLUMNS.get(name, name): json.dumps(value, ensure_ascii=False)
            if name in JSON_COLUMNS else value
            for name, value in changes.items()
        }
        if table not in {"group_members", "member_instances"}:
            fields["updated_at_ms"] = now_ms()
        if fields:
            assignments = ", ".join(f"{name} = ?" for name in fields)
            self.connection.execute(
                f"UPDATE {table} SET {assignments} WHERE id = ?", (*fields.values(), row_id),
            )

    def create_group(
        self, name: str, workspace_id: str, description: str = "",
    ) -> dict[str, Any]:
        group_id = uuid.uuid4().hex
        fields = {"name": name, "workspace_id": workspace_id}
        _group_changes(fields)
        ts = now_ms()
        legacy = "groups" in self._legacy_hops_tables
        with self.connection:
            self.connection.execute(
                f"""INSERT INTO groups (id, name, workspace_id, description,
                   created_at_ms, updated_at_ms{", max_hops" if legacy else ""})
                   VALUES (?, ?, ?, ?, ?, ?{", 4" if legacy else ""})""",
                (group_id, fields["name"], fields["workspace_id"], description.strip(), ts, ts),
            )
        return self.get_group(group_id)

    def get_group(self, group_id: str) -> dict[str, Any] | None:
        return self._one("SELECT * FROM groups WHERE id = ?", (group_id,))

    def list_groups(self, include_archived: bool = False) -> list[dict[str, Any]]:
        return self._many(
            """SELECT g.*, m.sender_name AS last_message_sender,
                      CASE WHEN m.sender_type = 'system' AND m.content LIKE '新话题：%' THEN '开启新话题'
                      WHEN m.images_json != '[]' THEN '[图片]' ||
                          CASE WHEN m.content != '' THEN ' ' || substr(m.content, 1, 160) ELSE '' END
                      ELSE substr(m.content, 1, 160) END AS last_message_preview,
                      m.created_at_ms AS last_message_at_ms,
                      (SELECT count(*) FROM group_members WHERE group_id = g.id) AS member_count
               FROM groups AS g
               LEFT JOIN group_messages AS m ON m.id = (
                   SELECT id FROM group_messages WHERE group_id = g.id
                   AND (status != 'streaming' OR content != '' OR images_json != '[]')
                   ORDER BY id DESC LIMIT 1
               )
               WHERE g.archived = 0 OR ?
               ORDER BY g.updated_at_ms DESC, g.rowid DESC""",
            (include_archived,),
        )

    def update_group(self, group_id: str, **changes: Any) -> dict[str, Any]:
        group = self.get_group(group_id)
        if group is None:
            raise KeyError(group_id)
        _group_changes(changes)
        with self.connection:
            self._update("groups", group_id, changes, GROUP_FIELDS)
            if any(field in changes and changes[field] != group[field] for field in ("name", "description")):
                self._invalidate_roster(group_id)
        return self.get_group(group_id)

    def clear_group_summary(self, group_id: str) -> None:
        with self.connection:
            self.connection.execute(
                """UPDATE groups SET summary = '', summary_until_msg_id = 0, updated_at_ms = ?
                   WHERE id = ?""",
                (now_ms(), group_id),
            )

    def topic_has_content(self, group: dict) -> bool:
        return bool(group["summary"] or self._one(
            """SELECT 1 WHERE EXISTS (
                   SELECT 1 FROM group_messages WHERE group_id = ? AND id > ? AND sender_type != 'system'
               ) OR EXISTS (
                   SELECT 1 FROM group_members WHERE group_id = ? AND session_id IS NOT NULL
               ) OR EXISTS (
                   SELECT 1 FROM member_instances WHERE group_id = ? AND session_id IS NOT NULL
               )""",
            (group["id"], group["topic_start_msg_id"], group["id"], group["id"]),
        ))

    def start_new_topic(self, group_id: str) -> dict[str, Any]:
        ts = now_ms()
        with self.connection:
            separator = self.connection.execute(
                """INSERT INTO group_messages (group_id, sender_type, sender_name, content,
                   status, created_at_ms, updated_at_ms) VALUES (?, 'system', '系统', ?, 'completed', ?, ?)""",
                (group_id, "开启新话题", ts, ts),
            ).lastrowid
            self.connection.execute(
                """UPDATE groups SET summary = '', summary_until_msg_id = 0,
                   topic_start_msg_id = ?, updated_at_ms = ? WHERE id = ?""",
                (separator, ts, group_id),
            )
            reset_sessions = 0
            for table in ("group_members", "member_instances"):
                reset_sessions += self.connection.execute(
                    f"SELECT count(*) FROM {table} WHERE group_id = ? AND session_id IS NOT NULL",
                    (group_id,),
                ).fetchone()[0]
                self.connection.execute(
                    f"""UPDATE {table} SET session_id = NULL, prompt_seeded = 0,
                       identity_prompt_hash = NULL, delegated_thinking_level = NULL,
                       last_seen_msg_id = ? WHERE group_id = ?""",
                    (separator, group_id),
                )
        self._refresh_session_bindings()
        return {"message": self.get_message(separator), "topic_start_msg_id": separator,
                "reset_sessions": reset_sessions}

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
    ) -> dict[str, Any]:
        fields = {"name": name, "runner_id": runner_id, "max_concurrency": max_concurrency, "can_edit_files": can_edit_files}
        if permission_mode is not _UNSET_PERMISSION:
            fields["permission_mode"] = permission_mode
        _validate_member_config(fields, "name", "模版名称")
        template_id = uuid.uuid4().hex
        self._check_member_template_name(fields["name"], template_id)
        ts = now_ms()
        with self.connection:
            inserted = self.connection.execute(
                """INSERT INTO member_templates (id, name, runner_id, model, thinking_level, service_tier, role_prompt,
                   is_lead, can_edit_files, permission_mode, max_concurrency, sort_order, created_at_ms, updated_at_ms)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?,
                       (SELECT coalesce(max(sort_order), -1) + 1 FROM member_templates), ?, ?)
                   ON CONFLICT(name) DO NOTHING""",
                (template_id, fields["name"], fields["runner_id"], model, thinking_level, service_tier, role_prompt,
                 is_lead, fields["can_edit_files"], fields["permission_mode"], max_concurrency, ts, ts),
            )
            if not inserted.rowcount:
                raise ValueError(f"模版 {fields['name']} 已存在")
        return self.get_member_template(template_id)

    def update_member_template(self, template_id: str, **changes: Any) -> dict[str, Any]:
        if self.get_member_template(template_id) is None:
            raise KeyError(template_id)
        _validate_member_config(changes, "name", "模版名称")
        if "name" in changes:
            self._check_member_template_name(changes["name"], template_id)
        try:
            with self.connection:
                self._update("member_templates", template_id, changes, TEMPLATE_FIELDS)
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
        for table in ("group_members", "member_instances"):
            self.connection.execute(
                f"UPDATE {table} SET prompt_seeded = 0 WHERE group_id = ? AND prompt_seeded = 1",
                (group_id,),
            )

    def _set_lead(self, group_id: str, member_id: str | None) -> None:
        self.connection.execute(
            "UPDATE group_members SET is_lead = 0 WHERE group_id = ? AND is_lead = 1", (group_id,),
        )
        if member_id is not None:
            self.connection.execute("UPDATE group_members SET is_lead = 1 WHERE id = ?", (member_id,))
        self.connection.execute(
            "UPDATE groups SET lead_member_id = ?, updated_at_ms = ? WHERE id = ?",
            (member_id, now_ms(), group_id),
        )

    def add_member(
        self, group_id: str, display_name: str, runner_id: str,
        *, role_prompt: str = "", is_lead: bool = False, can_edit_files: bool = True, permission_mode=_UNSET_PERMISSION,
        model: str | None = None, thinking_level: str | None = None, service_tier: str | None = None,
        color_tone: str = "info", max_concurrency: int = 1,
    ) -> dict[str, Any]:
        group = self.get_group(group_id)
        if group is None:
            raise KeyError(group_id)
        member_id = uuid.uuid4().hex
        fields = {"display_name": display_name, "runner_id": runner_id,
                  "max_concurrency": max_concurrency, "can_edit_files": can_edit_files}
        if permission_mode is not _UNSET_PERMISSION:
            fields["permission_mode"] = permission_mode
        self.validate_member_changes(group_id, member_id, fields)
        alias = (fields["display_name"],) if self._legacy_alias_column else ()
        with self.connection:
            self.connection.execute(
                f"""INSERT INTO group_members (id, group_id, {"alias," if alias else ""} display_name, role_prompt,
                   can_edit_files, permission_mode, runner_id, model, thinking_level, service_tier, color_tone, max_concurrency,
                   last_seen_msg_id, sort_order, created_at_ms)
                   VALUES (?, ?, {"?," if alias else ""} ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?,
                       (SELECT coalesce(max(sort_order), -1) + 1 FROM group_members WHERE group_id = ?), ?)""",
                (member_id, group_id, *alias, fields["display_name"], role_prompt, fields["can_edit_files"], fields["permission_mode"],
                 fields["runner_id"], model, thinking_level, service_tier, color_tone, max_concurrency,
                 group["topic_start_msg_id"], group_id, now_ms()),
            )
            if is_lead:
                self._set_lead(group_id, member_id)
            self._invalidate_roster(group_id)
        return self.get_member(member_id)

    def get_member(self, member_id: str) -> dict[str, Any] | None:
        return self._one("SELECT * FROM group_members WHERE id = ?", (member_id,))

    def _refresh_session_bindings(self) -> None:
        # 优先匹配独立成员，保留旧数据库跨表重复绑定时的查询顺序。
        self.session_bindings = {
            sid: (member_id, slot) for sid, member_id, slot in self.connection.execute(
                """SELECT session_id, member_id, slot_index FROM member_instances WHERE session_id IS NOT NULL
                   UNION ALL
                   SELECT session_id, id, NULL FROM group_members WHERE session_id IS NOT NULL""",
            )
        }

    def member_for_session(self, session_id: str) -> dict[str, Any] | None:
        binding = self.session_bindings.get(session_id)
        return self.get_execution(*binding) if binding is not None else None

    def list_member_instances(self, group_id=None, *, member_id=None) -> list[dict[str, Any]]:
        if member_id is not None:
            return self._many("SELECT * FROM member_instances WHERE member_id = ? ORDER BY slot_index", (member_id,))
        return self._many("SELECT * FROM member_instances WHERE group_id = ? ORDER BY slot_index", (group_id,))

    def get_instance_by_session(self, session_id: str) -> dict[str, Any] | None:
        return self._one("SELECT * FROM member_instances WHERE session_id = ?", (session_id,))

    def get_execution(self, member_id: str, slot: int | None) -> dict[str, Any] | None:
        member = self.get_member(member_id)
        if member is None or slot is None:
            return member
        instance = self._one(
            "SELECT * FROM member_instances WHERE member_id = ? AND slot_index = ?", (member_id, slot),
        )
        return execution_member(member, instance) if instance else None

    def get_or_create_instance(self, member_id: str, slot_index: int) -> dict[str, Any]:
        member = self.get_member(member_id)
        if member is None or not 1 <= slot_index <= member["max_concurrency"] or member["max_concurrency"] == 1:
            raise ValueError("成员实例槽位不可用")
        with self.connection:
            self.connection.execute(
                """INSERT INTO member_instances (id, member_id, group_id, slot_index, last_seen_msg_id, created_at_ms)
                   VALUES (?, ?, ?, ?, (SELECT topic_start_msg_id FROM groups WHERE id = ?), ?)
                   ON CONFLICT(member_id, slot_index) DO NOTHING""",
                (uuid.uuid4().hex, member_id, member["group_id"], slot_index, member["group_id"], now_ms()),
            )
        return self._one(
            "SELECT * FROM member_instances WHERE member_id = ? AND slot_index = ?", (member_id, slot_index),
        )

    def update_instance(self, instance_id: str, **changes: Any) -> dict[str, Any]:
        if "session_id" in changes:
            changes.update(prompt_seeded=False, identity_prompt_hash=None, delegated_thinking_level=None)
        with self.connection:
            self._update("member_instances", instance_id, changes, set(EXECUTION_FIELDS))
        if "session_id" in changes:
            self._refresh_session_bindings()
        return self._one("SELECT * FROM member_instances WHERE id = ?", (instance_id,))

    def update_execution(self, member: dict, **changes: Any) -> dict[str, Any]:
        if member.get("instance_id"):
            return execution_member(member, self.update_instance(member["instance_id"], **changes))
        return self.update_member(member["id"], **changes)

    def delete_member_instances(self, member_id: str, *, above_slot: int = 0) -> None:
        with self.connection:
            self.connection.execute(
                "DELETE FROM member_instances WHERE member_id = ? AND slot_index > ?", (member_id, above_slot),
            )
        self._refresh_session_bindings()

    def list_members(self, group_id: str) -> list[dict[str, Any]]:
        return self._many(
            "SELECT * FROM group_members WHERE group_id = ? ORDER BY sort_order, rowid", (group_id,),
        )

    def update_member(self, member_id: str, **changes: Any) -> dict[str, Any]:
        member = self.get_member(member_id)
        if member is None:
            raise KeyError(member_id)
        self.validate_member_changes(member["group_id"], member_id, changes)
        lead = changes.pop("is_lead", None)
        lead_changed = lead is not None and lead != member["is_lead"]
        changed = {field for field in changes if changes[field] != member.get(field)}
        maximum = changes.get("max_concurrency", member["max_concurrency"])
        topic_start = None
        multi_config_changed = (
            (member["max_concurrency"] > 1 or maximum > 1)
            and bool(changed & {"runner_id", "model", "thinking_level"})
        )
        if multi_config_changed or "max_concurrency" in changed:
            topic_start = self.get_group(member["group_id"])["topic_start_msg_id"]
        with self.connection:
            allowed = MEMBER_FIELDS | ({"alias"} if self._legacy_alias_column else set())
            if self._legacy_alias_column and "display_name" in changes:
                changes["alias"] = changes["display_name"]
            if maximum == 1 < member["max_concurrency"]:
                first = self.get_execution(member_id, 1)
                changes.update(
                    {key: first[key] for key in EXECUTION_FIELDS} if first else
                    dict(session_id=None, last_seen_msg_id=topic_start, prompt_seeded=False,
                         identity_prompt_hash=None, delegated_thinking_level=None)
                )
            if maximum < member["max_concurrency"]:
                self.connection.execute(
                    "DELETE FROM member_instances WHERE member_id = ? AND slot_index > ?",
                    (member_id, maximum if maximum > 1 else 0),
                )
            if multi_config_changed:
                changes.update(session_id=None, last_seen_msg_id=topic_start,
                               prompt_seeded=False, identity_prompt_hash=None, delegated_thinking_level=None)
                self.connection.execute(
                    """UPDATE member_instances SET session_id = NULL, last_seen_msg_id = ?,
                       prompt_seeded = 0, identity_prompt_hash = NULL, delegated_thinking_level = NULL
                       WHERE member_id = ?""",
                    (topic_start, member_id),
                )
            elif changed & {"role_prompt", "can_edit_files"}:
                changes.update(prompt_seeded=False, identity_prompt_hash=None)
                self.connection.execute(
                    "UPDATE member_instances SET prompt_seeded = 0, identity_prompt_hash = NULL WHERE member_id = ?",
                    (member_id,),
                )
            if "session_id" in changed:
                changes.update(prompt_seeded=False, identity_prompt_hash=None, delegated_thinking_level=None)
            self._update("group_members", member_id, changes, allowed)
            if member["max_concurrency"] == 1 < maximum:
                fields = ", ".join(EXECUTION_FIELDS)
                self.connection.execute(
                    f"""INSERT INTO member_instances (id, member_id, group_id, slot_index, {fields}, created_at_ms)
                        SELECT ?, id, group_id, 1, {fields}, ? FROM group_members
                        WHERE id = ? AND session_id IS NOT NULL""",
                    (uuid.uuid4().hex, now_ms(), member_id),
                )
                self._update("group_members", member_id, dict(
                    session_id=None, last_seen_msg_id=topic_start, prompt_seeded=False, identity_prompt_hash=None,
                    delegated_thinking_level=None,
                ), allowed)
            if lead_changed:
                self._set_lead(member["group_id"], member_id if lead else None)
            if lead_changed or changed & {"display_name", "sort_order"}:
                self._invalidate_roster(member["group_id"])
        if multi_config_changed or changed & {"session_id", "max_concurrency"}:
            self._refresh_session_bindings()
        return self.get_member(member_id)

    def remove_member(self, member_id: str) -> dict[str, Any]:
        member = self.get_member(member_id)
        if member is None:
            raise KeyError(member_id)
        with self.connection:
            self.connection.execute("DELETE FROM group_members WHERE id = ?", (member_id,))
            self._invalidate_roster(member["group_id"])
        self._refresh_session_bindings()
        return member

    def reset_member_session(
        self, member_id: str, summary: str, summary_until_msg_id: int, instance_slot: int | None = None,
    ) -> dict[str, Any]:
        member = self.get_execution(member_id, instance_slot)
        if member is None:
            raise KeyError(member_id)
        with self.connection:
            self.connection.execute(
                """UPDATE groups SET summary = ?, summary_until_msg_id = ?, updated_at_ms = ?
                   WHERE id = ? AND summary_until_msg_id <= ?""",
                (summary, summary_until_msg_id, now_ms(), member["group_id"], summary_until_msg_id),
            )
            table = "member_instances" if instance_slot is not None else "group_members"
            row_id = member.get("instance_id", member_id)
            self._update(table, row_id, dict(session_id=None, prompt_seeded=False,
                         identity_prompt_hash=None, delegated_thinking_level=None,
                         last_seen_msg_id=summary_until_msg_id), set(EXECUTION_FIELDS))
        self._refresh_session_bindings()
        return self.get_execution(member_id, instance_slot)

    def reset_instance_session(self, member_id: str, slot_index: int, summary: str, summary_until_msg_id: int):
        return self.reset_member_session(member_id, summary, summary_until_msg_id, slot_index)

    def session_tags(self) -> dict[str, dict[str, str]]:
        return {
            row["session_id"]: {"group_id": row["group_id"], "label": row["label"]}
            for row in self.connection.execute(
                """SELECT m.session_id, m.group_id, g.name || ' · ' || m.display_name AS label
                   FROM group_members AS m JOIN groups AS g ON g.id = m.group_id
                   WHERE m.session_id IS NOT NULL AND g.archived = 0
                   UNION ALL
                   SELECT i.session_id, i.group_id, g.name || ' · ' || m.display_name || '-' || i.slot_index
                   FROM member_instances AS i JOIN groups AS g ON g.id = i.group_id
                   JOIN group_members AS m ON m.id = i.member_id
                   WHERE i.session_id IS NOT NULL AND g.archived = 0""",
            )
        }

    def active_group_session_ids(self, group_id: str) -> set[str]:
        return {
            row["session_id"] for row in self.connection.execute(
                """SELECT session_id FROM group_members WHERE group_id = ? AND session_id IS NOT NULL
                   UNION
                   SELECT session_id FROM member_instances WHERE group_id = ? AND session_id IS NOT NULL""",
                (group_id, group_id),
            )
        }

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
        if self._data_dir is None:
            self._temporary_data = TemporaryDirectory(prefix="tether-agent-group-")
            self._data_dir = Path(self._temporary_data.name)
        directory = self._data_dir / "attachments"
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
        instance_slot: int | None = None, images: list[dict] | None = None,
    ) -> dict[str, Any]:
        if reply_to_msg_id is not None:
            reply_to = self.get_message(reply_to_msg_id)
            if reply_to is None or reply_to["group_id"] != group_id:
                raise ValueError("引用的消息不在当前群聊中")
        ts = now_ms()
        with ExitStack() as cleanup:
            attachments = self._persist_images(images or [], cleanup)
            with self.connection:
                result = self.connection.execute(
                    """INSERT INTO group_messages (group_id, relay_run_id, sender_type, sender_id, sender_name,
                       content, mentions_json, images_json, reply_to_msg_id, request_id, session_id, status, tool_hint,
                       thinking_level, instance_slot, created_at_ms, updated_at_ms)
                       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)""",
                    (group_id, relay_run_id, sender_type, sender_id, sender_name, content,
                     json.dumps(mentions, ensure_ascii=False), json.dumps(attachments, ensure_ascii=False),
                     reply_to_msg_id, request_id, session_id, status, tool_hint, thinking_level, instance_slot, ts, ts),
                )
                self.connection.execute("UPDATE groups SET updated_at_ms = ? WHERE id = ?", (ts, group_id))
            cleanup.pop_all()
        return self.get_message(result.lastrowid)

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

    def session_in_previous_topic(self, group_id: str, session_id: str, topic_start: int) -> bool:
        return topic_start > 0 and self._one(
            "SELECT 1 FROM group_messages WHERE group_id = ? AND id < ? AND session_id = ? LIMIT 1",
            (group_id, topic_start, session_id),
        ) is not None

    def list_messages(
        self, group_id: str, after_id: int = 0, before_id: int | None = None,
        limit: int | None = None, latest: bool = False, sender_name: str | None = None,
        include_streaming: bool = True, *, message_filter: tuple[str, tuple] | None = None,
    ) -> list[dict[str, Any]]:
        sql = "SELECT * FROM group_messages WHERE group_id = ? AND id > ?"
        params: list[Any] = [group_id, after_id]
        if before_id is not None:
            sql += " AND id < ?"
            params.append(before_id)
        if not include_streaming:
            sql += " AND status != 'streaming'"
        if sender_name is not None and sender_name.strip():
            sql += " AND sender_name = ? COLLATE NOCASE"
            params.append(sender_name.strip())
        if message_filter is not None:
            predicate, values = message_filter
            sql += f" AND ({predicate})"
            params.extend(values)
        sql += " ORDER BY id DESC" if latest else " ORDER BY id"
        if limit is not None:
            sql += " LIMIT ?"
            params.append(limit)
        messages = [self._message_with_deltas(message) for message in self._many(sql, tuple(params))]
        return messages[::-1] if latest else messages

    def list_streaming_messages(
        self, group_id: str, *, after_id: int = 0, message_filter: tuple[str, tuple] | None = None,
    ) -> list[dict[str, Any]]:
        predicate = "status = 'streaming'"
        values = ()
        if message_filter is not None:
            extra, values = message_filter
            predicate += f" AND ({extra})"
        return self.list_messages(group_id, after_id=after_id, message_filter=(predicate, values))

    def latest_track_messages(
        self, group_id: str, *, after_id: int = 0,
    ) -> dict[str, dict[str, Any]]:
        rows = self._many(
            """SELECT m.* FROM group_messages m
               JOIN (
                   SELECT sender_id, instance_slot, MAX(id) AS max_id
                   FROM group_messages
                   WHERE group_id = ? AND id > ? AND sender_type = 'member' AND sender_id IS NOT NULL
                   GROUP BY sender_id, instance_slot
               ) latest ON m.id = latest.max_id
               ORDER BY m.id DESC""",
            (group_id, after_id),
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
            "group_id = ? AND id > ? AND ("
            "(sender_type = 'member' AND sender_id = ? AND instance_slot IS ?)"
            " OR id IN ("
            "SELECT reply_to_msg_id FROM group_messages "
            "WHERE group_id = ? AND id > ? AND sender_type = 'member' AND sender_id = ? "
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
        include_system: bool = True, message_filter: tuple[str, tuple] | None = None,
    ) -> int:
        sql = "SELECT count(*) FROM group_messages WHERE group_id = ? AND id > ?"
        params: list[Any] = [group_id, after_id]
        if before_id is not None:
            sql += " AND id < ?"
            params.append(before_id)
        if not include_system:
            sql += " AND sender_type != 'system'"
        if message_filter is not None:
            predicate, values = message_filter
            sql += f" AND ({predicate})"
            params.extend(values)
        return self.connection.execute(sql, tuple(params)).fetchone()[0]

    def topic_ranges(self, group: dict) -> list[dict[str, Any]]:
        group_id = group["id"]
        current_id = group["topic_start_msg_id"]
        starts = self._many(
            """SELECT id, created_at_ms FROM group_messages
               WHERE group_id = ? AND sender_type = 'system' AND sender_name = '系统' AND id <= ?
               ORDER BY id""",
            (group_id, current_id),
        )
        if not starts or self.count_messages(group_id, before_id=starts[0]["id"], include_system=False):
            starts.insert(0, {"id": 0, "created_at_ms": group["created_at_ms"]})
        return [
            {
                **start,
                "ordinal": index + 1,
                "after_id": start["id"],
                "before_id": starts[index + 1]["id"] if index + 1 < len(starts) else None,
                "label": f"话题 {index + 1}" + (" · 当前话题" if start["id"] == current_id else ""),
            }
            for index, start in enumerate(starts)
        ]

    def topic_summary(self, group_id: str, topic: dict) -> dict[str, Any]:
        before_id = topic["before_id"]
        bounds = "group_id = ? AND id > ? AND sender_type != 'system'"
        params = (group_id, topic["after_id"])
        if before_id is not None:
            bounds += " AND id < ?"
            params += (before_id,)
        stats = self.connection.execute(
            f"""SELECT count(*), min(created_at_ms) FROM group_messages WHERE {bounds}""",
            params,
        ).fetchone()
        first = self._one(
            f"""SELECT * FROM group_messages WHERE {bounds}
                AND (length(trim(content, char(9) || char(10) || char(13) || ' ')) > 0 OR images_json != '[]')
                ORDER BY id LIMIT 1""",
            params,
        )
        return {**topic, "message_count": stats[0], "date_ms": stats[1] or topic["created_at_ms"], "first": first}

    def history_member_names(self, group_id: str) -> list[str]:
        return [row[0] for row in self.connection.execute(
            """SELECT DISTINCT sender_name FROM group_messages
               WHERE group_id = ? AND sender_type = 'member' AND sender_name != ''
               ORDER BY sender_name COLLATE NOCASE""",
            (group_id,),
        )]

    def search_messages(
        self, group_id: str, query: str, *, sender_name: str | None = None,
        sender_type: str | None = None, limit: int = 10, offset: int = 0,
    ) -> tuple[list[dict[str, Any]], int]:
        terms = query.casefold().split()
        sender_name = sender_name.strip() if sender_name else None
        if not terms and not (sender_type or sender_name):
            return [], 0
        group = self.get_group(group_id)
        if group is None:
            return [], 0
        sql = """SELECT * FROM group_messages
                 WHERE group_id = ? AND sender_type != 'system' AND status != 'streaming'"""
        params: list[Any] = [group_id]
        if sender_name:
            sql += " AND sender_name = ? COLLATE NOCASE"
            params.append(sender_name)
        if sender_type is not None:
            sql += " AND sender_type = ?"
            params.append(sender_type)
        sql += " ORDER BY id DESC"
        topics = self.topic_ranges(group)
        topic_index = len(topics) - 1
        matched: list[dict[str, Any]] = []
        total = 0
        for row in self.connection.execute(sql, tuple(params)):
            message = _record(row)
            haystack = f"{message['sender_name']}\n{message_text(message)}".casefold()
            if all(term in haystack for term in terms):
                if offset <= total < offset + limit:
                    while message["id"] <= topics[topic_index]["after_id"]:
                        topic_index -= 1
                    topic = topics[topic_index]
                    matched.append({
                        **message, "topic_id": topic["id"], "topic_ordinal": topic["ordinal"],
                        "topic_label": topic["label"],
                    })
                total += 1
        matched.reverse()
        return matched, total

    def run_context_messages(
        self, group_id: str, relay_run_id: str, member_id: str, after_id: int, instance_slot: int | None = None,
    ) -> list[dict[str, Any]]:
        return self._many(
            """SELECT * FROM group_messages WHERE group_id = ? AND relay_run_id = ? AND id > ?
               AND status = 'completed' AND NOT (sender_type = 'member' AND sender_id IS ? AND instance_slot IS ?)
               ORDER BY id""",
            (group_id, relay_run_id, after_id, member_id, instance_slot),
        )

    def unread_run_messages(self, run: dict, lead_id: str) -> list[dict[str, Any]]:
        delivered = set(run["lead_delivered"])
        return [
            message for message in self._many(
                """SELECT * FROM group_messages WHERE group_id = ? AND relay_run_id = ?
                   AND status = 'completed' AND NOT (sender_type = 'member' AND sender_id IS ?)
                   ORDER BY id""",
                (run["group_id"], run["id"], lead_id),
            )
            if message["id"] not in delivered
        ]

    def context_messages(self, group_id: str, member_id: str, after_id: int) -> list[dict[str, Any]]:
        return self._many(
            """SELECT * FROM group_messages WHERE group_id = ? AND id > ? AND status = 'completed'
               AND NOT (sender_type = 'member' AND sender_id IS ?) ORDER BY id""",
            (group_id, after_id, member_id),
        )

    def context_watermark(
        self, group_id: str, member_id: str, max_id: int, instance_slot: int | None = None,
    ) -> int:
        row = self.connection.execute(
            """SELECT min(id) FROM group_messages WHERE group_id = ? AND id <= ?
               AND status = 'streaming' AND NOT (sender_type = 'member' AND sender_id IS ? AND instance_slot IS ?)
               AND id > (SELECT topic_start_msg_id FROM groups WHERE id = ?)""",
            (group_id, max_id, member_id, instance_slot, group_id),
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
                f"""INSERT INTO relay_runs (id, group_id, trigger_msg_id, mode,
                   pending_queue_json, status, created_at_ms, updated_at_ms{", max_hops" if legacy else ""})
                   VALUES (?, ?, ?, ?, ?, 'active', ?, ?{", 4" if legacy else ""})""",
                (run_id, group_id, trigger_msg_id, mode, json.dumps(pending_queue, ensure_ascii=False), ts, ts),
            )
        return self.get_run(run_id)

    def get_run(self, run_id: str) -> dict[str, Any] | None:
        return self._one("SELECT * FROM relay_runs WHERE id = ?", (run_id,))

    def list_runs(self, group_id: str | None = None, statuses: tuple | list = ()) -> list[dict[str, Any]]:
        sql = "SELECT * FROM relay_runs WHERE 1"
        params = []
        if group_id is not None:
            sql += " AND group_id = ?"
            params.append(group_id)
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

    def add_unread(self, group_id: str) -> None:
        with self.connection:
            self.connection.execute("UPDATE groups SET unread_count = unread_count + 1 WHERE id = ?", (group_id,))

    def mark_read(self, group_id: str) -> None:
        with self.connection:
            self.connection.execute("UPDATE groups SET unread_count = 0 WHERE id = ?", (group_id,))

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
