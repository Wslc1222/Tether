#!/usr/bin/env python3
"""Tether 任务面板插件（v3 声明式 UI + 双目标 MCP 增删改查 + 一键跳转会话）。

产品边界：
- 极简单段内容模型（content），不拆分「标题/备注」，无优先级、无标签。
- 只能新增为「待办（todo）」；状态流转通过看板/列表操作、编辑或 MCP update_task 完成。
- 仅关联 Tether 已有工作区（未选则归为「未归类」）；绝不存储会话聊天正文，仅存可选 session_id 引用。
- 人手表单只暴露内容、工作区及编辑时的状态；MCP 可设置负责方和关联会话，界面提供会话跳转。
"""

from __future__ import annotations

import json
import os
import sys
import tempfile
import time
import uuid
from collections.abc import Iterable
from pathlib import Path
from typing import Any, Callable


PLUGIN_ID = "task-board"
STORE_FILENAME = "tasks.json"
STORE_SCHEMA_VERSION = 2
MAX_TASKS = 500
MAX_CONTENT_LEN = 2000
NONE_OPTION = "__none__"
UNASSIGNED_WS = "__unassigned__"

STATUSES = (
    ("todo", "待办", "muted"),
    ("in_progress", "进行中", "info"),
    ("needs_input", "待确认", "warning"),
    ("done", "已完成", "success"),
)
STATUS_META = {
    code: {"label": label, "tone": tone}
    for code, label, tone in STATUSES
}
VALID_STATUSES = tuple(STATUS_META.keys())
STATUS_OPTIONS = [{"value": code, "label": label} for code, label, _ in STATUSES]

LIST_STATUS_ORDER = ("in_progress", "needs_input", "todo", "done")

SESSION_STATUS_META = {
    "running": ("运行中", "info"),
    "completed": ("已完成", "success"),
    "failed": ("失败", "danger"),
    "cancelled": ("已取消", "warning"),
    "idle": ("空闲", "muted"),
}

TRANSITION_FAST = {"duration": "fast", "easing": "ease"}


def _surface_island_style(*, padding: int | list[int] | None = None, radius: int = 14) -> dict[str, Any]:
    style: dict[str, Any] = {
        "bg": "$surface.island",
        "border_color": "$border.highlight",
        "border_width": 1,
        "radius": radius,
        "elevation": "card",
        "inner_highlight": True,
    }
    if padding is not None:
        style["padding"] = padding
    return style


def _task_card_node_style() -> dict[str, Any]:
    return {
        "bg": "$surface.elevated",
        "border_color": "$border.highlight",
        "border_width": 1,
        "radius": 12,
        "elevation": "card",
        "inner_highlight": True,
        "hover": {
            "elevation": "raised",
            "translate_y": -1,
            "bg": "$tint.soft",
            "border_color": "$border.highlight",
        },
        "active": {
            "elevation": "none",
            "translate_y": 0,
            "bg": "$tint.selected",
        },
        "transition": dict(TRANSITION_FAST),
    }


def _sidebar_section_style() -> dict[str, Any]:
    return {
        "bg": "$surface.island",
        "border_color": "$border.hairline",
        "border_width": 1,
        "radius": 12,
        "padding": 10,
        "elevation": "card",
        "inner_highlight": True,
        "hover": {"border_color": "$border.highlight"},
        "transition": dict(TRANSITION_FAST),
    }


def _sidebar_action_button_style() -> dict[str, Any]:
    return {
        "bg": "$surface.elevated",
        "border_color": "$border.hairline",
        "border_width": 1,
        "radius": 10,
        "hover": {
            "bg": "$tint.soft",
            "border_color": "$border.highlight",
            "translate_y": -1,
        },
        "active": {
            "bg": "$tint.selected",
            "translate_y": 0,
        },
        "transition": dict(TRANSITION_FAST),
    }


def now_ms() -> int:
    return int(time.time() * 1000)


def format_relative_time(ts_ms: int | None) -> str:
    if not ts_ms:
        return ""
    diff_sec = max(0, int((now_ms() - ts_ms) / 1000))
    if diff_sec < 60:
        return "刚刚"
    if diff_sec < 3600:
        return f"{diff_sec // 60} 分钟前"
    if diff_sec < 86400:
        return f"{diff_sec // 3600} 小时前"
    days = diff_sec // 86400
    if days < 30:
        return f"{days} 天前"
    return time.strftime("%m-%d", time.localtime(ts_ms / 1000))


def truncate(text: str, limit: int) -> str:
    text = " ".join(text.strip().split())
    if len(text) <= limit:
        return text
    return text[: max(1, limit - 1)].rstrip() + "…"


def clean_optional_str(value: Any, limit: int = 200) -> str | None:
    if value is None:
        return None
    if not isinstance(value, str):
        value = str(value)
    value = value.strip()
    if not value or value == NONE_OPTION:
        return None
    return value[:limit]


def make_task_id() -> str:
    return f"task_{uuid.uuid4().hex[:8]}"


class TaskStore:
    """仅存储轻量任务记录，不存储任何会话消息正文。"""

    def __init__(self, path: Path | None = None) -> None:
        self.path = path
        self.tasks: list[dict[str, Any]] = []
        self.unread_task_ids: list[str] = []

    @property
    def unread_count(self) -> int:
        return len(self.unread_task_ids)

    def configure(self, data_dir: str | None) -> None:
        if not data_dir:
            self.path = None
            return
        self.path = Path(data_dir) / STORE_FILENAME
        self.load()

    def load(self) -> None:
        self.tasks = []
        self.unread_task_ids = []
        if not self.path or not self.path.exists():
            return
        try:
            raw = json.loads(self.path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return
        items = raw.get("tasks") if isinstance(raw, dict) else None
        if not isinstance(items, list):
            return
        loaded: list[dict[str, Any]] = []
        seen_ids: set[str] = set()
        for item in items:
            normalized = self._normalize_record(item)
            if normalized and normalized["id"] not in seen_ids:
                seen_ids.add(normalized["id"])
                loaded.append(normalized)
        self.tasks = loaded[:MAX_TASKS]
        if raw.get("schema_version") in (None, 1):
            # 旧版看板按更新时间显示，首次加载时保留用户看到的顺序。
            self.tasks.sort(key=lambda task: -task["updated_at_ms"])
        unread = raw.get("unread_task_ids")
        if isinstance(unread, list):
            task_ids = {task["id"] for task in self.tasks}
            self.unread_task_ids = list(dict.fromkeys(
                task_id for task_id in unread if isinstance(task_id, str) and task_id in task_ids
            ))

    def save(
        self,
        *,
        tasks: list[dict[str, Any]] | None = None,
        mark_unread: Iterable[str] = (),
        clear_unread: bool = False,
    ) -> None:
        tasks = self.tasks if tasks is None else tasks
        task_ids = {task["id"] for task in tasks}
        unread_task_ids = [] if clear_unread else list(dict.fromkeys(
            task_id for task_id in (*self.unread_task_ids, *mark_unread) if task_id in task_ids
        ))
        if not self.path:
            self.tasks = tasks
            self.unread_task_ids = unread_task_ids
            return
        self.path.parent.mkdir(parents=True, exist_ok=True)
        payload = json.dumps(
            {
                "schema_version": STORE_SCHEMA_VERSION,
                "unread_count": len(unread_task_ids),
                "unread_task_ids": unread_task_ids,
                "tasks": tasks,
            },
            ensure_ascii=False,
            indent=2,
        )
        fd, tmp_name = tempfile.mkstemp(
            prefix=".tasks-", suffix=".tmp", dir=str(self.path.parent)
        )
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as handle:
                handle.write(payload)
                handle.flush()
                os.fsync(handle.fileno())
            os.replace(tmp_name, self.path)
        except OSError:
            try:
                os.unlink(tmp_name)
            except OSError:
                pass
            raise
        self.tasks = tasks
        self.unread_task_ids = unread_task_ids

    def _normalize_record(self, item: Any) -> dict[str, Any] | None:
        if not isinstance(item, dict):
            return None
        content = clean_optional_str(item.get("content"), MAX_CONTENT_LEN)
        if not content:
            return None

        task_id = clean_optional_str(item.get("id"), 64) or make_task_id()
        status = item.get("status")
        if status not in STATUS_META:
            status = "todo"
        created = item.get("created_at_ms")
        updated = item.get("updated_at_ms")
        completed = item.get("completed_at_ms")
        ts = now_ms()
        return {
            "id": task_id,
            "content": content,
            "status": status,
            "workspace_id": clean_optional_str(item.get("workspace_id"), 128),
            "session_id": clean_optional_str(item.get("session_id"), 128),
            "assignee": clean_optional_str(item.get("assignee"), 64),
            "source": clean_optional_str(item.get("source"), 64) or "local",
            "created_at_ms": created if isinstance(created, int) else ts,
            "updated_at_ms": updated if isinstance(updated, int) else ts,
            "completed_at_ms": (
                completed
                if isinstance(completed, int)
                else (ts if status == "done" else None)
            ),
        }

    def get(self, task_id: str) -> dict[str, Any] | None:
        for task in self.tasks:
            if task["id"] == task_id:
                return task
        return None

    def create(
        self,
        *,
        content: str,
        workspace_id: str | None = None,
        session_id: str | None = None,
        assignee: str | None = None,
        source: str = "local",
        unread: bool = False,
    ) -> dict[str, Any]:
        """只能新增为待办（todo）。"""
        cleaned = clean_optional_str(content, MAX_CONTENT_LEN)
        if not cleaned:
            raise ValueError("待办内容不能为空")
        if len(self.tasks) >= MAX_TASKS:
            raise ValueError(f"任务数量已达上限（{MAX_TASKS} 条），请先清理已完成任务")
        ts = now_ms()
        record = {
            "id": make_task_id(),
            "content": cleaned,
            "status": "todo",
            "workspace_id": clean_optional_str(workspace_id, 128),
            "session_id": clean_optional_str(session_id, 128),
            "assignee": clean_optional_str(assignee, 64),
            "source": clean_optional_str(source, 64) or "local",
            "created_at_ms": ts,
            "updated_at_ms": ts,
            "completed_at_ms": None,
        }
        self.save(tasks=[record, *self.tasks], mark_unread=(record["id"],) if unread else ())
        return record

    def update(
        self, task_id: str, patch: dict[str, Any], *, unread: bool = False
    ) -> dict[str, Any]:
        task = self.get(task_id)
        if not task:
            raise KeyError(f"未找到任务：{task_id}")
        updated = task.copy()
        ts = now_ms()
        if "content" in patch:
            content = clean_optional_str(patch["content"], MAX_CONTENT_LEN)
            if not content:
                raise ValueError("待办内容不能为空")
            updated["content"] = content
        if "status" in patch and patch["status"] is not None:
            status = patch["status"]
            if status not in STATUS_META:
                raise ValueError(f"无效的任务状态：{status}")
            self._set_status(updated, status, ts)
        if "workspace_id" in patch:
            updated["workspace_id"] = clean_optional_str(patch["workspace_id"], 128)
        if "session_id" in patch:
            updated["session_id"] = clean_optional_str(patch["session_id"], 128)
        if "assignee" in patch:
            updated["assignee"] = clean_optional_str(patch["assignee"], 64)
        if "source" in patch and patch["source"]:
            updated["source"] = clean_optional_str(patch["source"], 64) or task["source"]
        if updated != task:
            updated["updated_at_ms"] = ts
            self.save(
                tasks=[updated if item is task else item for item in self.tasks],
                mark_unread=(task_id,) if unread and updated["status"] != task["status"] else (),
            )
        return updated

    @staticmethod
    def _set_status(task: dict[str, Any], status: str, ts: int) -> None:
        if status != task["status"]:
            task["status"] = status
            task["completed_at_ms"] = ts if status == "done" else None

    def move_task(
        self,
        task_id: str,
        target_status: str,
        before_task_id: str | None = None,
        *,
        unread: bool = False,
    ) -> bool:
        if task_id == before_task_id:
            return False
        if target_status not in STATUS_META:
            raise ValueError(f"无效的任务状态：{target_status}")
        task = self.get(task_id)
        if not task:
            raise KeyError(f"未找到任务：{task_id}")

        remaining = [item for item in self.tasks if item["id"] != task_id]
        destination = [item for item in remaining if item["status"] == target_status]
        if before_task_id is not None:
            before = self.get(before_task_id)
            if not before or before["status"] != target_status:
                return False
            index = remaining.index(before)
        else:
            index = remaining.index(destination[-1]) + 1 if destination else len(remaining)

        status_changed = task["status"] != target_status
        if not status_changed:
            current = [item for item in self.tasks if item["status"] == target_status]
            lane_index = destination.index(before) if before_task_id is not None else len(destination)
            if current.index(task) == lane_index:
                return False
        moved = task.copy()
        if status_changed:
            ts = now_ms()
            self._set_status(moved, target_status, ts)
            moved["updated_at_ms"] = ts
        remaining.insert(index, moved)
        self.save(tasks=remaining, mark_unread=(task_id,) if unread and status_changed else ())
        return True

    def delete(self, task_id: str) -> dict[str, Any]:
        task = self.get(task_id)
        if not task:
            raise KeyError(f"未找到任务：{task_id}")
        self.save(tasks=[item for item in self.tasks if item is not task])
        return task

    def clear_completed(self, workspace_id: str | None = None) -> list[dict[str, Any]]:
        ws = clean_optional_str(workspace_id, 128)
        removed: list[dict[str, Any]] = []
        kept: list[dict[str, Any]] = []
        for task in self.tasks:
            if task["status"] == "done" and (ws is None or task.get("workspace_id") == ws):
                removed.append(task)
            else:
                kept.append(task)
        if removed:
            self.save(tasks=kept)
        return removed


class TaskBoardPlugin:
    def __init__(self) -> None:
        self.store = TaskStore()
        self.sessions: dict[str, dict[str, Any]] = {}
        self.workspaces: dict[str, dict[str, Any]] = {}
        self.settings: dict[str, Any] = {
            "default_view": "kanban",
            "show_rail_badge": True,
            "confirm_clear_done": True,
        }
        self.active_workspace_id: str | None = None
        self.main_view_visible = False
        self.main_slot_visible = None
        self.main_view_dirty = True
        self.left_sidebar_visible = True
        self.left_sidebar_dirty = False
        self._last_rail_badge: int | None = None

        self.view_mode: str = "kanban"
        self.view_mode_override: bool = False
        self.status_filter: str = "all"
        self.workspace_filter: str = "all"
        self.search_query: str = ""
        self.quick_add_seq: int = 0
        self.search_seq: int = 0
        self.selected_task_id: str | None = None
        self._view_context: tuple[str | None, str | None] | None = None

        self._next_rpc_id = 1
        self._pending: dict[Any, Callable[[bool, Any, Any], None]] = {}

    # ---- NDJSON 双向传输 ----

    def emit(self, frame: dict[str, Any]) -> None:
        sys.stdout.write(json.dumps(frame, ensure_ascii=False) + "\n")
        sys.stdout.flush()

    def notify(self, event: str, **params: Any) -> None:
        self.emit({"event": event, "params": params})

    def request(
        self,
        method: str,
        params: dict[str, Any],
        on_reply: Callable[[bool, Any, Any], None] | None = None,
    ) -> int:
        req_id = self._next_rpc_id
        self._next_rpc_id += 1
        if on_reply is not None:
            self._pending[req_id] = on_reply
        self.emit({"id": req_id, "method": method, "params": params})
        return req_id

    def respond_ok(self, req_id: Any, result: Any) -> None:
        self.emit({"id": req_id, "ok": True, "result": result})

    def respond_err(self, req_id: Any, code: str, message: str) -> None:
        self.emit({"id": req_id, "ok": False, "error": {"code": code, "message": message}})

    def log(self, level: str, message: str) -> None:
        self.notify("app.log", level=level, message=message)

    def toast(self, message: str, tone: str = "info") -> None:
        self.notify("app.toast", message=message, tone=tone)

    # ---- MCP 工具与资源注册 ----

    def register_mcp(self) -> None:
        status_enum = list(VALID_STATUSES)
        tools = [
            {
                "name": "list_tasks",
                "description": "查询任务面板中的任务列表与各状态统计，支持按状态、工作区、关联会话、负责方或关键字筛选。",
                "annotations": {
                    "read_only_hint": True,
                    "destructive_hint": False,
                    "idempotent_hint": True,
                    "open_world_hint": False,
                },
                "input_schema": {
                    "type": "object",
                    "additionalProperties": False,
                    "properties": {
                        "status": {
                            "type": "string",
                            "enum": status_enum,
                            "description": "按任务状态筛选：todo（待办）、in_progress（进行中）、needs_input（待确认）、done（已完成）。",
                        },
                        "workspace_id": {"type": "string", "description": "按关联工作区 ID 筛选。"},
                        "session_id": {"type": "string", "description": "按关联 Tether 会话 ID 筛选。"},
                        "assignee": {"type": "string", "description": "按负责方精确筛选。"},
                        "query": {"type": "string", "description": "按任务内容、负责方或关联会话标题模糊匹配。"},
                        "include_done": {
                            "type": "boolean",
                            "description": "未指定 status 时是否包含已完成任务，默认 true。",
                        },
                        "limit": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 200,
                            "description": "最多返回的任务条数，默认 100。",
                        },
                    },
                },
            },
            {
                "name": "get_task",
                "description": "按 task_id 读取单条任务详情及关联会话的实时状态。",
                "annotations": {
                    "read_only_hint": True,
                    "destructive_hint": False,
                    "idempotent_hint": True,
                    "open_world_hint": False,
                },
                "input_schema": {
                    "type": "object",
                    "additionalProperties": False,
                    "required": ["task_id"],
                    "properties": {
                        "task_id": {"type": "string", "minLength": 1, "description": "任务 ID。"},
                    },
                },
            },
            {
                "name": "create_task",
                "description": "在任务面板的「待办（todo）」列新增一条任务记录（新任务固定创建为待办；如需变更状态请调用 update_task）。",
                "annotations": {
                    "read_only_hint": False,
                    "destructive_hint": False,
                    "idempotent_hint": False,
                    "open_world_hint": False,
                },
                "input_schema": {
                    "type": "object",
                    "additionalProperties": False,
                    "required": ["content"],
                    "properties": {
                        "content": {
                            "type": "string",
                            "minLength": 1,
                            "maxLength": MAX_CONTENT_LEN,
                            "description": "任务内容（直接描述要做的事项，无需拆标题）。",
                        },
                        "workspace_id": {
                            "type": "string",
                            "description": "关联工作区 ID。若省略且传入有效 session_id，会自动补全该会话所属工作区。",
                        },
                        "session_id": {
                            "type": "string",
                            "description": "关联的 Tether 会话 ID，用于实时展示状态及点击跳转。",
                        },
                        "assignee": {
                            "type": "string",
                            "description": "负责方标识，如 dot、grok、codex、agy。",
                        },
                    },
                },
            },
            {
                "name": "update_task",
                "description": "更新任务面板中的指定任务，支持修改内容、状态列（todo/in_progress/needs_input/done）、负责方及关联 session_id/workspace_id（传空字符串或 null 可解除关联）。",
                "annotations": {
                    "read_only_hint": False,
                    "destructive_hint": False,
                    "idempotent_hint": False,
                    "open_world_hint": False,
                },
                "input_schema": {
                    "type": "object",
                    "additionalProperties": False,
                    "required": ["task_id"],
                    "properties": {
                        "task_id": {"type": "string", "minLength": 1, "description": "要更新的任务 ID。"},
                        "content": {"type": "string", "minLength": 1, "maxLength": MAX_CONTENT_LEN},
                        "status": {"type": "string", "enum": status_enum},
                        "workspace_id": {"type": ["string", "null"]},
                        "session_id": {"type": ["string", "null"]},
                        "assignee": {"type": ["string", "null"]},
                    },
                },
            },
            {
                "name": "delete_task",
                "description": "从任务面板中删除指定 task_id 的任务记录（不会删除关联的 Tether 会话）。",
                "annotations": {
                    "read_only_hint": False,
                    "destructive_hint": True,
                    "idempotent_hint": False,
                    "open_world_hint": False,
                },
                "input_schema": {
                    "type": "object",
                    "additionalProperties": False,
                    "required": ["task_id"],
                    "properties": {
                        "task_id": {"type": "string", "minLength": 1, "description": "要删除的任务 ID。"},
                    },
                },
            },
            {
                "name": "clear_completed",
                "description": "批量清理任务面板中已完成（done）的任务，可选仅清理指定工作区。",
                "annotations": {
                    "read_only_hint": False,
                    "destructive_hint": True,
                    "idempotent_hint": False,
                    "open_world_hint": False,
                },
                "input_schema": {
                    "type": "object",
                    "additionalProperties": False,
                    "properties": {
                        "workspace_id": {"type": "string", "description": "可选：仅清理该工作区下的已完成任务。"},
                    },
                },
            },
        ]
        resources = [
            {
                "uri": "task-board://board",
                "name": "任务面板实时快照",
                "description": "包含各状态统计与全部任务（附实时关联会话状态）的 JSON 快照。",
                "mime_type": "application/json",
            }
        ]

        def on_tools_registered(ok: bool, _result: Any, error: Any) -> None:
            if not ok:
                msg = (error or {}).get("message", "未知错误")
                self.log("error", f"注册任务面板 MCP 工具失败：{msg}")

        def on_resources_registered(ok: bool, _result: Any, error: Any) -> None:
            if not ok:
                msg = (error or {}).get("message", "未知错误")
                self.log("warning", f"注册任务面板 MCP 资源失败：{msg}")

        self.request("mcp.register_tools", {"tools": tools}, on_tools_registered)
        self.request("mcp.register_resources", {"resources": resources}, on_resources_registered)

    # ---- 数据丰富（实时叠加会话与工作区元数据，不落盘会话内容）----

    def _effective_workspace_id(self, task: dict[str, Any]) -> str | None:
        ws = task.get("workspace_id")
        if ws:
            return ws
        sid = task.get("session_id")
        if sid and sid in self.sessions:
            return self.sessions[sid].get("workspace_id")
        return None

    def enrich_task(self, task: dict[str, Any]) -> dict[str, Any]:
        session_id = task.get("session_id")
        session = self.sessions.get(session_id) if session_id else None
        workspace_id = self._effective_workspace_id(task)
        workspace = self.workspaces.get(workspace_id) if workspace_id else None

        enriched = dict(task)
        enriched["status_label"] = STATUS_META[task["status"]]["label"]
        enriched["workspace_name"] = workspace.get("name") if workspace else None
        enriched["session"] = (
            {
                "id": session_id,
                "exists": session is not None,
                "title": session.get("title") if session else None,
                "status": session.get("status") if session else None,
                "runner_id": session.get("runner_id") if session else None,
                "workspace_id": session.get("workspace_id") if session else None,
            }
            if session_id
            else None
        )
        return enriched

    def status_counts(self, tasks: list[dict[str, Any]] | None = None) -> dict[str, int]:
        source = self.store.tasks if tasks is None else tasks
        counts = {code: 0 for code in VALID_STATUSES}
        for task in source:
            status = task.get("status")
            if status in counts:
                counts[status] += 1
        counts["total"] = len(source)
        counts["active"] = counts["in_progress"] + counts["needs_input"]
        return counts

    def sort_tasks(self, tasks: list[dict[str, Any]]) -> list[dict[str, Any]]:
        return sorted(
            tasks,
            key=lambda task: (1 if task["status"] == "done" else 0, -(task.get("updated_at_ms") or 0)),
        )

    def filter_tasks(
        self,
        *,
        status: str | None = None,
        workspace_id: str | None = None,
        session_id: str | None = None,
        assignee: str | None = None,
        query: str | None = None,
        include_done: bool = True,
    ) -> list[dict[str, Any]]:
        q = (query or "").strip().lower()
        result: list[dict[str, Any]] = []
        for task in self.store.tasks:
            if status and status != "all":
                if task["status"] != status:
                    continue
            elif not include_done and task["status"] == "done":
                continue
            if workspace_id == UNASSIGNED_WS:
                if self._effective_workspace_id(task) is not None:
                    continue
            elif workspace_id and workspace_id != "all":
                if self._effective_workspace_id(task) != workspace_id:
                    continue
            if session_id and task.get("session_id") != session_id:
                continue
            if assignee and (task.get("assignee") or "").lower() != assignee.strip().lower():
                continue
            if q:
                session = self.sessions.get(task.get("session_id") or "")
                haystack = " ".join(
                    [
                        task.get("content", ""),
                        task.get("assignee") or "",
                        (session or {}).get("title") or "",
                    ]
                ).lower()
                if q not in haystack:
                    continue
            result.append(task)
        return result

    # ---- MCP 请求处理 ----

    def handle_mcp_call(self, req_id: Any, params: dict[str, Any]) -> None:
        tool_name = params.get("tool_name")
        caller = params.get("caller") or "mcp"
        args = params.get("arguments") or {}
        try:
            if tool_name == "list_tasks":
                limit = max(1, min(200, int(args.get("limit", 100))))
                matched = self.filter_tasks(
                    status=args.get("status"),
                    workspace_id=args.get("workspace_id"),
                    session_id=args.get("session_id"),
                    assignee=args.get("assignee"),
                    query=args.get("query"),
                    include_done=args.get("include_done", True),
                )
                sliced = [self.enrich_task(task) for task in self.sort_tasks(matched)[:limit]]
                counts = self.status_counts()
                structured = {
                    "counts": counts,
                    "matched": len(matched),
                    "returned": len(sliced),
                    "tasks": sliced,
                }
                summary = (
                    f"共 {counts['total']} 条任务（待办 {counts['todo']} / 进行中 {counts['in_progress']} / "
                    f"待确认 {counts['needs_input']} / 已完成 {counts['done']}），本次匹配 {len(matched)} 条。"
                )
                self.respond_ok(
                    req_id,
                    {
                        "content": [{"type": "text", "text": summary}],
                        "structured_content": structured,
                    },
                )
                return

            if tool_name == "get_task":
                task_id = args.get("task_id", "")
                task = self.store.get(task_id)
                if not task:
                    self.respond_err(req_id, "not_found", f"未找到任务：{task_id}")
                    return
                enriched = self.enrich_task(task)
                self.respond_ok(
                    req_id,
                    {
                        "content": [
                            {
                                "type": "text",
                                "text": f"任务 {enriched['id']}「{truncate(enriched['content'], 36)}」· {enriched['status_label']}",
                            }
                        ],
                        "structured_content": {"task": enriched},
                    },
                )
                return

            if tool_name == "create_task":
                session_id = clean_optional_str(args.get("session_id"), 128)
                workspace_id = clean_optional_str(args.get("workspace_id"), 128)
                if not workspace_id and session_id and session_id in self.sessions:
                    workspace_id = self.sessions[session_id].get("workspace_id")
                task = self.store.create(
                    content=args.get("content", ""),
                    workspace_id=workspace_id,
                    session_id=session_id,
                    assignee=args.get("assignee"),
                    source=f"mcp:{caller}",
                    unread=not self.main_view_visible,
                )
                enriched = self.enrich_task(task)
                self.render_all()
                self.respond_ok(
                    req_id,
                    {
                        "content": [
                            {
                                "type": "text",
                                "text": f"已创建待办 {enriched['id']}「{truncate(enriched['content'], 36)}」",
                            }
                        ],
                        "structured_content": {"task": enriched, "counts": self.status_counts()},
                    },
                )
                return

            if tool_name == "update_task":
                task_id = args.get("task_id", "")
                patch = {k: v for k, v in args.items() if k != "task_id"}
                if (
                    "session_id" in patch
                    and "workspace_id" not in patch
                    and clean_optional_str(patch.get("session_id"), 128) in self.sessions
                ):
                    existing = self.store.get(task_id)
                    if existing and not existing.get("workspace_id"):
                        sid = clean_optional_str(patch.get("session_id"), 128)
                        patch["workspace_id"] = self.sessions[sid].get("workspace_id")
                task = self.store.update(task_id, patch, unread=not self.main_view_visible)
                enriched = self.enrich_task(task)
                self.render_all()
                self.respond_ok(
                    req_id,
                    {
                        "content": [
                            {
                                "type": "text",
                                "text": f"已更新任务 {enriched['id']}（{enriched['status_label']}）",
                            }
                        ],
                        "structured_content": {"task": enriched, "counts": self.status_counts()},
                    },
                )
                return

            if tool_name == "delete_task":
                task_id = args.get("task_id", "")
                removed = self.store.delete(task_id)
                if self.selected_task_id == task_id:
                    self.selected_task_id = None
                self.render_all()
                self.respond_ok(
                    req_id,
                    {
                        "content": [
                            {"type": "text", "text": f"已删除任务 {removed['id']}"}
                        ],
                        "structured_content": {
                            "deleted": True,
                            "task_id": removed["id"],
                            "counts": self.status_counts(),
                        },
                    },
                )
                return

            if tool_name == "clear_completed":
                removed = self.store.clear_completed(args.get("workspace_id"))
                removed_ids = {item["id"] for item in removed}
                if self.selected_task_id in removed_ids:
                    self.selected_task_id = None
                self.render_all()
                self.respond_ok(
                    req_id,
                    {
                        "content": [{"type": "text", "text": f"已清理 {len(removed)} 条已完成任务"}],
                        "structured_content": {
                            "removed_count": len(removed),
                            "removed_ids": [item["id"] for item in removed],
                            "counts": self.status_counts(),
                        },
                    },
                )
                return

            self.respond_err(req_id, "not_found", f"未知工具：{tool_name}")
        except KeyError as err:
            self.respond_err(req_id, "not_found", err.args[0] if err.args else str(err))
        except ValueError as err:
            self.respond_err(req_id, "invalid_params", str(err))
        except OSError as err:
            self.respond_err(req_id, "internal", f"持久化任务数据失败：{err}")

    def handle_mcp_read_resource(self, req_id: Any, params: dict[str, Any]) -> None:
        uri = params.get("uri")
        if uri != "task-board://board":
            self.respond_err(req_id, "not_found", f"未找到资源：{uri}")
            return
        payload = {
            "counts": self.status_counts(),
            "tasks": [self.enrich_task(task) for task in self.sort_tasks(self.store.tasks)],
        }
        self.respond_ok(
            req_id,
            {
                "contents": [
                    {
                        "uri": uri,
                        "mime_type": "application/json",
                        "text": json.dumps(payload, ensure_ascii=False, indent=2),
                    }
                ]
            },
        )

    # ---- 导航与极简表单弹窗（不暴露负责方/关联会话/标签/优先级/标题）----

    def navigate_to_session(self, session_id: str | None) -> None:
        if not session_id:
            self.toast("该任务未关联会话", "warning")
            return
        if session_id not in self.sessions:
            self.toast("关联的会话已不存在或已被删除", "warning")
            return

        def on_nav(ok: bool, _result: Any, error: Any) -> None:
            if not ok:
                msg = (error or {}).get("message", "跳转会话失败")
                self.toast(msg, "warning")

        self.request(
            "app.navigate",
            {"view": "command", "session_id": session_id},
            on_nav,
        )

    def _workspace_select_options(self, current_workspace_id: str | None = None) -> list[dict[str, str]]:
        options = [{"value": NONE_OPTION, "label": "未归类"}]
        seen = {NONE_OPTION}
        for ws in sorted(self.workspaces.values(), key=lambda item: (item.get("name") or "").lower()):
            wid = ws["id"]
            seen.add(wid)
            options.append({"value": wid, "label": ws.get("name") or wid})
        if current_workspace_id and current_workspace_id not in seen:
            options.append({"value": current_workspace_id, "label": f"未知工作区 ({current_workspace_id[:8]})"})
        return options

    def open_task_dialog(self, task: dict[str, Any] | None = None) -> None:
        is_edit = task is not None
        default_ws = (
            task.get("workspace_id")
            if task
            else (
                self.workspace_filter
                if self.workspace_filter not in ("all", UNASSIGNED_WS)
                else self.active_workspace_id
            )
        )

        fields: list[dict[str, Any]] = [
            {
                "key": "content",
                "label": "待办内容" if not is_edit else "内容",
                "kind": "textarea",
                "required": True,
                "default": task["content"] if task else "",
                "placeholder": "直接记下要做的事…",
            },
        ]
        # 新建固定进入「待办」，仅在编辑已有任务时允许改状态
        if is_edit and task is not None:
            fields.append(
                {
                    "key": "status",
                    "label": "状态",
                    "kind": "select",
                    "default": task["status"],
                    "options": STATUS_OPTIONS,
                }
            )
        fields.append(
            {
                "key": "workspace_id",
                "label": "工作区",
                "kind": "select",
                "default": default_ws or NONE_OPTION,
                "options": self._workspace_select_options(default_ws),
            }
        )

        dialog = {
            "title": "编辑任务" if is_edit else "新建待办",
            "submit_label": "保存" if is_edit else "创建待办",
            "cancel_label": "取消",
            "fields": fields,
        }

        def on_dialog_reply(ok: bool, result: Any, error: Any) -> None:
            if not ok:
                msg = (error or {}).get("message", "无法打开表单")
                self.toast(msg, "warning")
                return
            if not isinstance(result, dict) or not result.get("submitted"):
                return
            values = result.get("values") or {}
            workspace_id = clean_optional_str(values.get("workspace_id"), 128)
            try:
                if is_edit and task is not None:
                    self.store.update(
                        task["id"],
                        {
                            "content": values.get("content", ""),
                            "status": values.get("status") or task["status"],
                            "workspace_id": workspace_id,
                        },
                        unread=not self.main_view_visible,
                    )
                    self.toast("已保存", "success")
                else:
                    created = self.store.create(
                        content=values.get("content", ""),
                        workspace_id=workspace_id,
                        source="local",
                        unread=not self.main_view_visible,
                    )
                    self.selected_task_id = created["id"]
                    self.toast("已添加到「待办」", "success")
                self.render_all()
            except (ValueError, KeyError, OSError) as err:
                self.toast(str(err), "warning")

        self.request("ui.show_dialog", dialog, on_dialog_reply)

    def confirm_and_clear_done(self) -> None:
        ws = None if self.workspace_filter in ("all", UNASSIGNED_WS) else self.workspace_filter
        done_count = sum(
            1
            for task in self.store.tasks
            if task["status"] == "done" and (ws is None or self._effective_workspace_id(task) == ws)
        )
        if done_count == 0:
            self.toast("没有可清理的已完成任务", "info")
            return
        if not self.settings.get("confirm_clear_done", True):
            self._perform_clear_done(ws)
            return

        dialog = {
            "title": "清理已完成任务",
            "description": f"确定移除 {done_count} 条已完成任务？不会影响关联会话。",
            "submit_label": "确认清理",
            "cancel_label": "取消",
            "fields": [],
        }

        def on_confirm(ok: bool, result: Any, _error: Any) -> None:
            if ok and isinstance(result, dict) and result.get("submitted"):
                self._perform_clear_done(ws)

        self.request("ui.show_dialog", dialog, on_confirm)

    def _perform_clear_done(self, workspace_id: str | None) -> None:
        removed = self.store.clear_completed(workspace_id)
        removed_ids = {item["id"] for item in removed}
        if self.selected_task_id in removed_ids:
            self.selected_task_id = None
        self.toast(f"已清理 {len(removed)} 条已完成任务", "success")
        self.render_all()

    # ---- UI 动作处理 ----

    def handle_action(self, params: dict[str, Any]) -> None:
        action = params.get("action_id")
        payload = params.get("payload")

        if action == "new_task":
            self.open_task_dialog(None)
            return

        if action == "quick_add":
            raw = (payload or {}).get("value", "") if isinstance(payload, dict) else ""
            content = clean_optional_str(raw, MAX_CONTENT_LEN)
            if not content:
                self.toast("请输入待办内容", "warning")
                return
            target_ws = (
                self.workspace_filter
                if self.workspace_filter not in ("all", UNASSIGNED_WS)
                else self.active_workspace_id
            )
            try:
                created = self.store.create(
                    content=content,
                    workspace_id=target_ws,
                    source="local",
                    unread=not self.main_view_visible,
                )
                self.selected_task_id = created["id"]
                self.quick_add_seq += 1
                self.toast("已添加到「待办」", "success")
                self.render_all()
            except (ValueError, OSError) as err:
                self.toast(str(err), "warning")
            return

        if action == "set_view":
            value = (payload or {}).get("value") if isinstance(payload, dict) else None
            if value in ("kanban", "list"):
                self.view_mode = value
                self.view_mode_override = True
                self.render_all()
            return

        if action == "filter_status":
            value = (payload or {}).get("status") if isinstance(payload, dict) else None
            if value == "all" or value in STATUS_META:
                self.status_filter = value
                self.render_all()
            return

        if action == "filter_workspace":
            value = (payload or {}).get("value") if isinstance(payload, dict) else None
            if isinstance(value, str):
                self.workspace_filter = value
                self.render_all()
            return

        if action == "search":
            value = (payload or {}).get("value", "") if isinstance(payload, dict) else ""
            self.search_query = value.strip() if isinstance(value, str) else ""
            self.render_all()
            return

        if action == "reset_filters":
            self.status_filter = "all"
            self.workspace_filter = "all"
            self.search_query = ""
            self.search_seq += 1
            self.render_all()
            return

        if action == "clear_done":
            self.confirm_and_clear_done()
            return

        if action == "open_session":
            session_id = (payload or {}).get("session_id") if isinstance(payload, dict) else None
            self.navigate_to_session(session_id)
            return

        if action == "select_task":
            task_id = (payload or {}).get("task_id") if isinstance(payload, dict) else None
            task = self.store.get(task_id) if isinstance(task_id, str) else None
            if not task:
                return
            self.selected_task_id = None if self.selected_task_id == task["id"] else task["id"]
            self.render_all()
            return

        if action == "move_task_drop":
            if not isinstance(payload, dict):
                return
            drag, drop = payload.get("drag"), payload.get("drop")
            if not isinstance(drag, dict) or not isinstance(drop, dict):
                return
            task_id = drag.get("task_id")
            status = drop.get("status")
            before = drop.get("before_task_id")
            if not isinstance(task_id, str) or not isinstance(status, str):
                return
            if before is not None and not isinstance(before, str):
                return
            try:
                if self.store.move_task(task_id, status, before, unread=not self.main_view_visible):
                    self.render_all()
            except (KeyError, ValueError, OSError) as err:
                self.toast(str(err), "warning")
            return

        if action == "change_selected_status":
            status = payload.get("value") if isinstance(payload, dict) else None
            if not self.selected_task_id or not isinstance(status, str) or status not in STATUS_META:
                return
            try:
                self.store.update(
                    self.selected_task_id, {"status": status}, unread=not self.main_view_visible
                )
                self.render_all()
            except (KeyError, OSError) as err:
                self.toast(str(err), "warning")
            return

        if action == "edit_task":
            task_id = (payload or {}).get("task_id") if isinstance(payload, dict) else None
            task = self.store.get(task_id) if isinstance(task_id, str) else None
            if task:
                self.open_task_dialog(task)
            else:
                self.toast("该任务不存在", "warning")
            return

        if action == "delete_task":
            task_id = (payload or {}).get("task_id") if isinstance(payload, dict) else None
            if isinstance(task_id, str):
                try:
                    removed = self.store.delete(task_id)
                    if self.selected_task_id == task_id:
                        self.selected_task_id = None
                    self.toast(f"已删除「{truncate(removed['content'], 20)}」", "info")
                    self.render_all()
                except (KeyError, OSError) as err:
                    self.toast(str(err), "warning")
            return

    # ---- 声明式 GPUI 视图构建（使用升级后的 ChatKit 风格原语）----

    def _session_link(self, task: dict[str, Any]) -> dict[str, Any] | None:
        sid = task.get("session_id")
        if not sid:
            return None
        session = self.sessions.get(sid)
        if not session:
            return {
                "kind": "text",
                "value": "会话已删除",
                "style": "caption",
                "tone": "muted",
                "node_style": {"text_color": "$text.secondary"},
            }
        s_label, s_tone = SESSION_STATUS_META.get(session.get("status", ""), ("会话", "muted"))
        title = session.get("title") or sid[:8]
        is_info = s_tone == "info"
        return {
            "kind": "box", "direction": "row", "gap": "none", "align": "center",
            "fit_content": True, "surface": "accent" if is_info else "inset",
            "radius": "sm", "padding_x": "xs",
            "node_style": {
                "bg": "$tint.selected" if is_info else "$surface.inset",
                "border_color": "$border.highlight" if is_info else "$border.hairline",
                "border_width": 1,
                "radius": 999,
                "hover": {
                    "bg": "$tint.selected",
                    "border_color": "$border.highlight",
                    "translate_y": -1,
                },
                "transition": dict(TRANSITION_FAST),
            },
            "children": [
                {"kind": "dot", "tone": s_tone, "size": 5.0, "pulse": session.get("status") == "running"},
                {
                    "kind": "button",
                    "label": truncate(title, 8),
                    "tone": "ghost",
                    "size": "xs",
                    "icon": "external-link",
                    "action_id": "open_session",
                    "payload": {"session_id": sid},
                    "tooltip": f"打开关联会话 · {title}（{s_label}）",
                },
            ],
        }

    def _task_icon_actions(self, task_id: str) -> list[dict[str, Any]]:
        return [
            {
                "kind": "button",
                "label": label,
                "icon": icon,
                "icon_only": True,
                "tone": "ghost",
                "size": "xs",
                "action_id": action_id,
                "payload": {"task_id": task_id},
            }
            for label, icon, action_id in (
                ("编辑", "pencil", "edit_task"),
                ("删除", "trash-2", "delete_task"),
            )
        ]

    def _build_task_card(self, task: dict[str, Any]) -> dict[str, Any]:
        tid = task["id"]
        status = task["status"]
        children: list[dict[str, Any]] = [
            {
                "kind": "text",
                "value": task["content"],
                "style": "label" if status != "done" else "body",
                "tone": "muted" if status == "done" else None,
                "max_lines": 2,
                "node_style": {
                    "text_color": "$text.secondary" if status == "done" else "$text.primary",
                },
            }
        ]

        if status == "in_progress":
            title = children[0]
            children[0] = {
                "kind": "row", "align": "center", "gap": "xs", "children": [
                    {"kind": "dot", "tone": "info", "size": 6.0, "pulse": True},
                    {"kind": "box", "grow": True, "children": [title]},
                ],
            }
        if session_link := self._session_link(task):
            children.append(session_link)

        workspace = self.workspaces.get(self._effective_workspace_id(task))
        workspace_name = workspace.get("name") if workspace else None
        footer = [
            {"kind": "icon", "name": "folder-closed", "size": 13, "tone": "muted"},
            {
                "kind": "box", "grow": True, "tooltip": workspace_name, "children": [
                    {"kind": "text", "value": workspace_name or "未归类", "style": "caption",
                     "tone": "muted", "truncate": True},
                ],
            },
            {"kind": "text", "value": format_relative_time(task.get("updated_at_ms")),
             "style": "caption", "tone": "muted"},
            {"kind": "row", "gap": "none", "wrap": False, "reveal_on_hover": True,
             "children": self._task_icon_actions(tid)},
        ]

        return {
            "kind": "box",
            "key": f"task-card-{tid}",
            "surface": "surface",
            "border": True,
            "radius": "md",
            "padding": "sm",
            "gap": "xs",
            "node_style": _task_card_node_style(),
            "tooltip": truncate(task["content"], 200),
            "drag_type": "task_card",
            "drag_payload": {"task_id": tid},
            "drop_accept": "task_card",
            "drop_action_id": "move_task_drop",
            "drop_payload": {"status": status, "before_task_id": tid},
            "children": [
                *children,
                {"kind": "row", "gap": "xs", "align": "center", "wrap": False, "children": footer},
            ],
        }

    def _quick_add_input(self, placeholder: str, *, grow: bool = False) -> dict[str, Any]:
        node: dict[str, Any] = {
            "kind": "input",
            "key": f"quick-add-input-{self.quick_add_seq}",
            "action_id": "quick_add",
            "value": "",
            "label": "快速添加待办",
            "placeholder": placeholder,
        }
        if grow:
            node["grow"] = True
        return node

    def _build_kanban(self, tasks: list[dict[str, Any]]) -> dict[str, Any]:
        grouped: dict[str, list[dict[str, Any]]] = {code: [] for code in VALID_STATUSES}
        for task in tasks:
            grouped[task["status"]].append(task)

        single_lane = self.status_filter in STATUS_META
        columns: list[dict[str, Any]] = []
        for code, label, tone in STATUSES:
            if single_lane and code != self.status_filter:
                continue
            lane_tasks = grouped[code]
            children: list[dict[str, Any]] = [
                {
                    "kind": "row",
                    "align": "center",
                    "gap": "xs",
                    "wrap": False,
                    "children": [
                        {"kind": "dot", "tone": tone, "size": 7.0, "pulse": code == "in_progress" and bool(lane_tasks)},
                        {"kind": "text", "value": label, "style": "label"},
                        {
                            "kind": "text",
                            "value": str(len(lane_tasks)),
                            "style": "caption",
                            "tone": "muted",
                            "node_style": {
                                "bg": "$surface.inset",
                                "border_color": "$border.hairline",
                                "border_width": 1,
                                "radius": 999,
                                "padding": [1, 7],
                                "text_color": "$text.secondary",
                            },
                        },
                    ],
                }
            ]
            if code == "todo":
                children.append(self._quick_add_input("+ 输入待办，回车添加…"))

            cards = [self._build_task_card(task) for task in lane_tasks]
            if not cards:
                cards.append({"kind": "text", "value": "暂无", "style": "caption", "tone": "muted"})
            elif single_lane:
                cards = [{"kind": "grid", "columns": 2, "gap": "sm", "children": cards}]
            children.append({
                "kind": "scroll",
                "key": f"kanban-scroll-{code}",
                "grow": True,
                "children": [{"kind": "column", "gap": "sm", "children": cards}],
            })

            lane_style = _surface_island_style(padding=10, radius=14)
            if code == "in_progress" and lane_tasks:
                lane_style["gradient"] = {
                    "from": "$surface.island",
                    "to": "$tint.soft",
                    "angle_deg": 180,
                }
            columns.append({
                "kind": "box",
                "key": f"kanban-col-{code}",
                "grow": True,
                "surface": "lane",
                "tone": tone,
                "border": True,
                "radius": "lg",
                "padding": "sm",
                "gap": "sm",
                "node_style": lane_style,
                "drop_accept": "task_card",
                "drop_action_id": "move_task_drop",
                "drop_payload": {"status": code, "before_task_id": None},
                "children": children,
            })

        if single_lane:
            return columns[0]
        return {
            "kind": "grid",
            "key": "kanban-board",
            "columns": 4,
            "grow": True,
            "gap": "md",
            "min_column_width": 168.0,
            "children": columns,
        }

    def _build_grouped_list(self, tasks: list[dict[str, Any]]) -> dict[str, Any]:
        children: list[dict[str, Any]] = [
            {
                "kind": "box",
                "key": "list-quick-add",
                "direction": "row",
                "surface": "surface",
                "border": True,
                "padding": "sm",
                "radius": "md",
                "align": "center",
                "gap": "sm",
                "node_style": {
                    "bg": "$surface.elevated",
                    "border_color": "$border.highlight",
                    "border_width": 1,
                    "radius": 12,
                    "elevation": "card",
                    "inner_highlight": True,
                    "hover": {
                        "elevation": "raised",
                        "border_color": "$accent",
                    },
                    "transition": dict(TRANSITION_FAST),
                },
                "children": [
                    {"kind": "icon", "name": "plus", "tone": "muted", "size": 14},
                    self._quick_add_input("输入新待办，按回车添加到「待办」…", grow=True),
                    {"kind": "kbd", "keys": "↵"},
                ],
            }
        ]

        grouped: dict[str, list[dict[str, Any]]] = {code: [] for code in VALID_STATUSES}
        for task in tasks:
            grouped[task["status"]].append(task)

        target_codes = (
            [self.status_filter] if self.status_filter in STATUS_META else list(LIST_STATUS_ORDER)
        )
        groups: list[dict[str, Any]] = []
        for code in target_codes:
            group_tasks = grouped[code]
            if not group_tasks:
                continue
            meta = STATUS_META[code]
            list_items: list[dict[str, Any]] = []
            for task in group_tasks:
                tid = task["id"]
                selected = self.selected_task_id == tid
                row = [
                    {
                        "kind": "box", "direction": "row", "align": "center", "gap": "sm",
                        "grow": True, "min_height": 32, "tooltip": truncate(task["content"], 200),
                        "action_id": "select_task", "payload": {"task_id": tid},
                        "children": [
                            {"kind": "icon", "name": "circle-check", "tone": "success", "size": 14}
                            if code == "done" else
                            {"kind": "dot", "tone": meta["tone"], "size": 7, "pulse": code == "in_progress"},
                            {"kind": "text", "value": task["content"], "truncate": True,
                             "style": "label" if selected else "body",
                             "tone": "muted" if code == "done" and not selected else None},
                        ],
                    },
                ]
                link = self._session_link(task)
                if selected:
                    row.append({
                        "kind": "row", "key": f"selected-detail-{tid}",
                        "align": "center", "gap": "xs", "wrap": False,
                        "children": [
                            {"kind": "box", "width": 92, "children": [{
                                "kind": "select", "action_id": "change_selected_status",
                                "selected": code, "options": STATUS_OPTIONS,
                            }]},
                            *([link] if link else []),
                            *self._task_icon_actions(tid),
                        ],
                    })
                else:
                    if link:
                        row.append(link)
                    workspace = self.workspaces.get(self._effective_workspace_id(task)) or {}
                    for value, width in ((workspace.get("name") or "未归类", 84),
                                         (format_relative_time(task.get("updated_at_ms")), 68)):
                        row.append({
                            "kind": "box", "width": width, "tooltip": value,
                            "children": [{"kind": "text", "value": value, "style": "caption",
                                          "tone": "muted", "align": "right", "truncate": True}],
                        })
                row_style: dict[str, Any] = (
                    {
                        "bg": "$tint.selected",
                        "border_color": "$border.highlight",
                        "border_width": 1,
                        "radius": 10,
                        "elevation": "card",
                        "inner_highlight": True,
                        "transition": dict(TRANSITION_FAST),
                    }
                    if selected
                    else {
                        "bg": "$surface.elevated",
                        "border_color": "$border.hairline",
                        "border_width": 1,
                        "radius": 10,
                        "hover": {
                            "bg": "$tint.soft",
                            "border_color": "$border.highlight",
                            "translate_y": -1,
                        },
                        "transition": dict(TRANSITION_FAST),
                    }
                )
                list_items.append({
                    "kind": "box", "key": f"task-row-{tid}", "direction": "row",
                    "surface": "accent" if selected else "surface", "radius": "md",
                    "align": "center", "gap": "sm", "padding_x": "sm", "padding_y": "xs",
                    "min_height": 48, "node_style": row_style, "children": row,
                })
            groups.append(
                {
                    "kind": "box",
                    "key": f"list-group-box-{code}",
                    "surface": "lane",
                    "tone": meta["tone"],
                    "border": True,
                    "padding": "sm",
                    "radius": "lg",
                    "node_style": _surface_island_style(padding=10, radius=14),
                    "children": [
                        {
                            "kind": "collapsible",
                            "key": f"list-group-{code}",
                            "title": f"{meta['label']} · {len(group_tasks)}",
                            "icon": "dot",
                            "tone": meta["tone"],
                            "default_open": True,
                            "children": [{"kind": "column", "gap": "xs", "children": list_items}],
                        }
                    ],
                }
            )
        children.append({
            "kind": "scroll",
            "key": "grouped-list-scroll",
            "grow": True,
            "children": [{
                "kind": "column",
                "gap": "md",
                "children": groups or [{"kind": "empty_state", "title": "暂无任务"}],
            }],
        })
        return {
            "kind": "column",
            "key": "grouped-list",
            "grow": True,
            "gap": "md",
            "children": children,
        }

    def build_left_sidebar(self) -> dict[str, Any]:
        counts = self.status_counts()
        nav_items = [
            {
                "id": "nav-all",
                "title": "全部任务", "icon": "layers", "badge": str(counts["total"]),
                "selected": self.status_filter == "all",
                "action_id": "filter_status",
                "payload": {"status": "all"},
            }
        ]
        for code, label, tone in STATUSES:
            nav_items.append(
                {
                    "id": f"nav-{code}",
                    "title": label, "badge": str(counts[code]),
                    "icon": "dot",
                    "tone": tone,
                    "selected": self.status_filter == code,
                    "action_id": "filter_status",
                    "payload": {"status": code},
                }
            )

        ws_counts: dict[str, int] = {}
        unassigned_count = 0
        for task in self.store.tasks:
            wid = self._effective_workspace_id(task)
            if wid:
                ws_counts[wid] = ws_counts.get(wid, 0) + 1
            else:
                unassigned_count += 1

        ws_items: list[dict[str, Any]] = [
            {
                "id": "ws-all",
                "title": "全部工作区", "icon": "blocks", "badge": str(counts["total"]),
                "selected": self.workspace_filter == "all",
                "action_id": "filter_workspace",
                "payload": {"value": "all"},
            }
        ]
        for ws in sorted(self.workspaces.values(), key=lambda item: (item.get("name") or "").lower()):
            wid = ws["id"]
            ws_items.append(
                {
                    "id": f"ws-{wid}",
                    "title": ws.get("name") or wid, "badge": str(ws_counts.get(wid, 0)),
                    "icon": "folder-open" if self.workspace_filter == wid else "folder-closed",
                    "selected": self.workspace_filter == wid,
                    "action_id": "filter_workspace",
                    "payload": {"value": wid},
                }
            )
        if unassigned_count > 0 or self.workspace_filter == UNASSIGNED_WS:
            ws_items.append(
                {
                    "id": "ws-unassigned",
                    "title": "未归类", "icon": "archive", "badge": str(unassigned_count),
                    "selected": self.workspace_filter == UNASSIGNED_WS,
                    "action_id": "filter_workspace",
                    "payload": {"value": UNASSIGNED_WS},
                }
            )

        children: list[dict[str, Any]] = [
            {
                "kind": "section",
                "title": "状态",
                "node_style": _sidebar_section_style(),
                "children": [{"kind": "list", "key": "status-nav", "items": nav_items}],
            },
            {"kind": "divider"},
            {
                "kind": "section",
                "title": "工作区",
                "node_style": _sidebar_section_style(),
                "children": [{"kind": "list", "key": "workspace-nav", "items": ws_items}],
            },
        ]

        has_filters = (
            self.status_filter != "all"
            or self.workspace_filter != "all"
            or bool(self.search_query)
        )
        actions: list[dict[str, Any]] = []
        if has_filters:
            actions.append(
                {
                    "kind": "button",
                    "label": "重置筛选", "icon": "rotate-cw",
                    "action_id": "reset_filters",
                    "tone": "ghost",
                    "full_width": True,
                    "node_style": _sidebar_action_button_style(),
                }
            )
        if counts["done"] > 0:
            actions.append(
                {
                    "kind": "button",
                    "label": f"清理已完成（{counts['done']}）",
                    "action_id": "clear_done", "icon": "trash-2",
                    "tone": "ghost",
                    "full_width": True,
                    "node_style": _sidebar_action_button_style(),
                }
            )
        if actions:
            children.append({"kind": "divider"})
            children.append({"kind": "column", "gap": "xs", "children": actions})

        return {"kind": "column", "key": "sidebar-root", "gap": "md", "children": children}

    def build_main_view(self) -> dict[str, Any]:
        all_counts = self.status_counts()
        filtered = self.filter_tasks(
            status=self.status_filter,
            workspace_id=self.workspace_filter,
            query=self.search_query,
        )

        summary_pills: list[dict[str, Any]] = [
            {
                "kind": "text",
                "value": f"{len(filtered)} 项"
                if len(filtered) == all_counts["total"]
                else f"{len(filtered)} / {all_counts['total']} 项",
                "style": "caption",
                "tone": "muted",
                "node_style": {
                    "bg": "$surface.inset",
                    "border_color": "$border.hairline",
                    "border_width": 1,
                    "radius": 999,
                    "padding": [3, 9],
                    "text_color": "$text.secondary",
                },
            }
        ]
        if all_counts["in_progress"] > 0:
            summary_pills.append(
                {
                    "kind": "badge",
                    "label": f"进行中 {all_counts['in_progress']}",
                    "tone": "info",
                    "node_style": {
                        "bg": "$tint.selected",
                        "border_color": "$border.highlight",
                        "border_width": 1,
                        "radius": 999,
                        "text_color": "$accent.text",
                    },
                }
            )
        if all_counts["needs_input"] > 0:
            summary_pills.append(
                {
                    "kind": "badge",
                    "label": f"待确认 {all_counts['needs_input']}",
                    "tone": "warning",
                    "node_style": {
                        "bg": "$tint.soft",
                        "border_color": "$border.highlight",
                        "border_width": 1,
                        "radius": 999,
                        "text_color": "$status.warning",
                    },
                }
            )

        toolbar = {
            "kind": "row",
            "key": "main-toolbar",
            "align": "center",
            "justify": "between",
            "gap": "md",
            "wrap": False,
            "node_style": _surface_island_style(padding=[8, 12], radius=14),
            "children": [
                {
                    "kind": "row",
                    "align": "center",
                    "gap": "sm",
                    "wrap": False,
                    "children": [
                        {
                            "kind": "segmented",
                            "key": "view-switcher",
                            "action_id": "set_view",
                            "selected": self.view_mode,
                            "options": [
                                {"value": "kanban", "label": "看板"},
                                {"value": "list", "label": "列表"},
                            ],
                        },
                        *summary_pills,
                    ],
                },
                {
                    "kind": "input",
                    "key": f"search-input-{self.search_seq}",
                    "action_id": "search",
                    "value": self.search_query,
                    "label": "搜索任务",
                    "placeholder": "搜索任务…",
                    "width": 220.0,
                },
            ],
        }

        body = (
            self._build_kanban(filtered)
            if self.view_mode == "kanban"
            else self._build_grouped_list(filtered)
        )

        return {
            "kind": "column",
            "key": "main-root",
            "grow": True,
            "gap": "md",
            "children": [
                toolbar,
                body,
            ],
        }

    def _render_rail_badge(self) -> None:
        count = self.store.unread_count if self.settings.get("show_rail_badge", True) else 0
        if count != self._last_rail_badge:
            self._last_rail_badge = count
            self.notify("ui.set_badge", target="rail", count=count)

    def _sync_view_context(self) -> None:
        # 筛选暂时隐藏选中项时只切换上报的上下文，不改变列表的选中状态。
        selected = None
        if self.selected_task_id:
            filtered = self.filter_tasks(
                status=self.status_filter, workspace_id=self.workspace_filter, query=self.search_query
            )
            selected = next((task for task in filtered if task["id"] == self.selected_task_id), None)
        workspace_id = self._effective_workspace_id(selected) if selected else self.workspace_filter
        session_id = selected.get("session_id") if selected else None
        if workspace_id not in self.workspaces:
            workspace_id = session_id = None
        elif self.sessions.get(session_id, {}).get("workspace_id") != workspace_id:
            session_id = None
        if self._view_context != (workspace_id, session_id):
            self.request("app.set_view_context", {
                "workspace_id": workspace_id, "session_id": session_id, "runner_ids": [],
            })
            self._view_context = (workspace_id, session_id)

    def render_all(self) -> None:
        self._sync_view_context()
        self._render_rail_badge()
        if self.left_sidebar_visible:
            self._render_left_sidebar()
        else:
            self.left_sidebar_dirty = True
        self.main_view_dirty = True
        if self.main_view_visible:
            self._render_main_view()

    def _render_left_sidebar(self) -> None:
        self.notify("ui.render", slot="left_sidebar", root=self.build_left_sidebar())
        self.left_sidebar_dirty = False

    def _set_left_sidebar_visible(self, visible: bool) -> None:
        became_visible = visible and not self.left_sidebar_visible
        self.left_sidebar_visible = visible
        if not visible:
            self.left_sidebar_dirty = True
        elif became_visible and self.left_sidebar_dirty:
            self._render_left_sidebar()

    def _render_main_view(self) -> None:
        self.notify("ui.render", slot="main_view", root=self.build_main_view())
        self.main_view_dirty = False

    def _set_main_view_visible(self, visible: bool) -> None:
        became_visible = visible and not self.main_view_visible
        self.main_view_visible = visible
        if not visible:
            self.main_view_dirty = True
        if visible and (became_visible or self.store.unread_count):
            if self.store.unread_count:
                self.store.save(clear_unread=True)
            self._render_rail_badge()
        if became_visible and self.main_view_dirty:
            self._render_main_view()

    def _update_app_state(self, app_state: dict[str, Any]) -> None:
        self.active_workspace_id = app_state.get("active_workspace_id")
        if "active_view" in app_state and self.main_slot_visible is None:
            self._set_main_view_visible(app_state["active_view"] in (PLUGIN_ID, f"plugin:{PLUGIN_ID}"))

    # ---- 帧分发入口 ----

    def handle_frame(self, frame: dict[str, Any]) -> bool:
        if "ok" in frame and "id" in frame:
            callback = self._pending.pop(frame["id"], None)
            if callback:
                callback(bool(frame.get("ok")), frame.get("result"), frame.get("error"))
            return True

        if "method" in frame and "id" in frame:
            method = frame["method"]
            req_id = frame["id"]
            params = frame.get("params") or {}
            if method == "mcp.call_tool":
                self.handle_mcp_call(req_id, params)
            elif method == "mcp.read_resource":
                self.handle_mcp_read_resource(req_id, params)
            else:
                self.respond_err(req_id, "not_found", f"不支持的方法：{method}")
            return True

        event = frame.get("event")
        params = frame.get("params") or {}
        if event == "host.shutdown":
            return False

        if event == "host.init":
            if params.get("protocol_version") != 3:
                sys.exit("需要 Tether 插件协议 v3")
            self.store.configure(params.get("data_dir"))
            self.settings.update(params.get("settings") or {})
            if not self.view_mode_override and self.settings.get("default_view") in ("kanban", "list"):
                self.view_mode = self.settings["default_view"]
            snapshot = params.get("snapshot") or {}
            self.sessions = {item["id"]: item for item in snapshot.get("sessions", []) if "id" in item}
            self.workspaces = {
                item["id"]: item for item in snapshot.get("workspaces", []) if "id" in item
            }
            self.register_mcp()
            self.render_all()
            self._update_app_state(params.get("app") or {})
            return True

        if event == "app.changed":
            self._update_app_state(params.get("app") or {})
            return True

        if event == "ui.slot_state":
            slot = params.get("slot")
            if slot == "main_view":
                self.main_slot_visible = bool(params.get("visible"))
                self._set_main_view_visible(self.main_slot_visible)
            elif slot == "left_sidebar":
                self._set_left_sidebar_visible(bool(params.get("visible")))
            return True

        if event == "settings.updated":
            self.settings.update(params.get("settings") or {})
            if not self.view_mode_override and self.settings.get("default_view") in ("kanban", "list"):
                self.view_mode = self.settings["default_view"]
            self.render_all()
            return True

        if event in ("core.session_updated", "core.session_deleted"):
            if event == "core.session_updated":
                session = params.get("session")
                if not isinstance(session, dict) or "id" not in session:
                    return True
                session_id = session["id"]
                previous = self.sessions.get(session_id)
                self.sessions[session_id] = session
            else:
                session_id = params.get("session_id")
                if not session_id:
                    return True
                previous = self.sessions.pop(session_id, None)
                session = None

            previous_fields = previous or {}
            current_fields = session or {}
            badge_changed = (previous is None) != (session is None) or any(
                previous_fields.get(key) != current_fields.get(key) for key in ("title", "status")
            )
            workspace_changed = previous_fields.get("workspace_id") != current_fields.get("workspace_id")
            linked_tasks = [task for task in self.store.tasks if task.get("session_id") == session_id]
            status_changed = session is None or previous is None or previous.get("status") != session.get("status")
            mark_unread = []
            if status_changed and not self.main_view_visible:
                mark_unread = [task["id"] for task in linked_tasks if task["status"] != "done"]
                if mark_unread:
                    self.store.save(mark_unread=mark_unread)
            if mark_unread or any(
                badge_changed or (workspace_changed and not task.get("workspace_id"))
                for task in linked_tasks
            ):
                if not self.main_view_visible and not self.left_sidebar_visible:
                    self._sync_view_context()
                    self._render_rail_badge()
                    self.left_sidebar_dirty = True
                    self.main_view_dirty = True
                else:
                    self.render_all()
            elif workspace_changed and linked_tasks:
                self._sync_view_context()
            return True

        if event == "core.workspace_changed":
            workspaces = params.get("workspaces") or []
            self.workspaces = {item["id"]: item for item in workspaces if "id" in item}
            if (
                self.workspace_filter not in ("all", UNASSIGNED_WS)
                and self.workspace_filter not in self.workspaces
            ):
                self.workspace_filter = "all"
            self.render_all()
            return True

        if event == "ui.action":
            self.handle_action(params)
            return True

        return True


def main() -> None:
    plugin = TaskBoardPlugin()
    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        try:
            frame = json.loads(raw)
        except ValueError:
            plugin.log("warning", "忽略无法解析的 JSON 帧")
            continue
        if not isinstance(frame, dict):
            continue
        try:
            if not plugin.handle_frame(frame):
                break
        except Exception as err:  # noqa: BLE001
            plugin.log("error", f"处理消息异常：{err}")


if __name__ == "__main__":
    main()
