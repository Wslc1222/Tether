"""Tether 群聊插件的 NDJSON 入口。"""

from __future__ import annotations

import json
import queue
import sqlite3
import sys
import threading
import time
import uuid
from collections import OrderedDict
from dataclasses import dataclass, field

import avatars
import mcp
import ui
from orchestrator import STREAM_FLUSH_INTERVAL, Orchestrator
from store import (
    MEMBER_CONFIG_FIELDS, MEMBER_PERMISSION_MODES, MEMBER_SELECTION_FIELDS, Store, execution_key,
    execution_name, same_member_selection,
)


PATCH_INTERVAL = 0.120
WATCHDOG_INTERVAL = 15
PAGE_SIZE = 10
RECENT_MAIN_PAGES = 32
TOPICS_PAGE_SIZE = 5
# 宿主按 2 MiB 读取 NDJSON 行，为视图节点和 RPC 字段预留空间。
PAGE_CONTENT_BYTES = 2 * 1024 * 1024 - 128 * 1024
DEFAULT_SETTINGS = {
    "context_warn_percent": 70,
    "show_rail_badge": True,
    "follow_up_mode": "steer",
    "watchdog_idle_seconds": 180,
    "watchdog_tool_seconds": 1800,
}


@dataclass
class MainPage:
    before_id: int | None
    current_limit: int
    byte_capped: bool
    oldest_displayed: int | None
    view_mode: str
    member_filter: tuple[str, int | None] | None
    reading_revision: int
    reply_to_msg_id: int | None
    composer_draft: str


@dataclass
class HistoryView:
    mode: str = "topics"
    query: str = ""
    sender: str = "all"
    topic_limit: int = TOPICS_PAGE_SIZE
    search_offset: int = 0
    topic_id: str | None = None
    anchor_id: int | None = None
    before_id: int | None = None
    after_id: int | None = None
    expanded_messages: set[int] = field(default_factory=set)


class AgentGroupPlugin:
    def __init__(self, output=None, clock=time.monotonic):
        self.output = sys.stdout if output is None else output
        self.clock = clock
        self.output_lock = threading.Lock()
        self.callbacks = {}
        self.next_rpc_id = 1
        self.store = None
        self.settings = DEFAULT_SETTINGS.copy()
        self.sessions = {}
        self.dirty_unread_sessions: dict[str, dict[str, str | None]] = {}
        self.unread_clears = {}
        self.notification_items = None
        self.session_tags_dirty = False
        self.workspaces = {}
        self.runners = {}
        self.view_context = None
        self.view_scope = None
        self.context_dirty = False
        self.bots = {}
        self.active_workspace_id = None
        self.visible = False
        self.slot_visibility = {}
        self.group_query = ""
        self.archive = HistoryView()
        self.relay_page = 0
        self.roster_page = 0
        self.canvas_names = True
        self.decision_picks = {}
        self.surfaces = {}  # 按物理槽位记录入口，兼容桌面与远端分别挂载。
        self.panel_tab = "canvas"
        self.panel_member_form = None
        self.panel_group_settings = {}
        self.panel_revision = 0
        self.quick_draft = ""
        self.quick_busy = False
        self.quick_revision = 0
        self.modal_kind = None
        self.history = None
        self.history_revision = 0
        self.modal_template_form = None
        self.modal_revision = 0
        self.group_id = None
        self.topic_id = None
        self.control_index = 0
        self.reply_to_msg_id = None
        self.composer_revision = 0
        self.composer_initial_value = ""
        self.composer_draft = ""
        self.composer_busy = False
        self.composer_actions_dirty = False
        self.main_pages: OrderedDict[tuple[str, str], MainPage] = OrderedDict()
        self.reading_revision = 0
        self.next_reading_revision = 0
        self.before_id = None
        self.current_limit = PAGE_SIZE
        self.current_byte_capped = False
        self.oldest_displayed = None
        self.displayed = {}
        self.view_mode = "all"
        self.member_filter = None
        self.expanded_messages = set()
        self.needs_render = False
        self.dirty_slots = {"main_view", "main_header", "header_tools", "right_panel"}
        self.render_requests = 0
        self.patch_ids = set()
        self.next_patch_at = 0.0
        self.next_watchdog_at = None

    def emit(self, frame):
        line = json.dumps(frame, ensure_ascii=False, separators=(",", ":"))
        with self.output_lock:
            self.output.write(line + "\n")
            self.output.flush()

    def notify(self, event, **params):
        self.emit({"event": event, "params": params})

    def rpc(self, method, params, callback=None):
        request_id = self.next_rpc_id
        self.next_rpc_id += 1
        if callback is not None:
            self.callbacks[request_id] = callback
        self.emit({"id": request_id, "method": method, "params": params})

    def log(self, level, message):
        self.notify("app.log", level=level, message=message)

    def toast(self, message, tone="info"):
        self.notify("app.toast", message=message, tone=tone)

    def initialize(self, params):
        if params["protocol_version"] != 3:
            raise SystemExit("需要 Tether 插件协议 v3")
        self.store = Store(params["data_dir"])
        self.store.recover()
        self.clean_avatars()
        self.update_settings(params.get("settings", {}))
        snapshot = params["snapshot"]
        self.sessions = {item["id"]: item for item in snapshot["sessions"]}
        self.workspaces = {item["id"]: item for item in snapshot["workspaces"]}
        self.runners = {item["id"]: item for item in snapshot["runners"]}
        self.orchestrator = Orchestrator(self)
        groups = self.store.list_groups()
        if groups:
            self.group_id = groups[0]["id"]
            self.topic_id = groups[0]["active_topic_id"]
        for sid, (topic_id, _, _) in self.store.session_bindings.items():
            session = self.sessions.get(sid, {})
            if session.get("unread") and session.get("status") != "running":
                self.dirty_unread_sessions.setdefault(topic_id, {})[sid] = None
        self.update_app(params.get("app", {}))

        def on_bots(ok, result, _error):
            if ok:
                self.bots = {bot["id"]: bot["display_name"] for bot in result["bots"]}
            mcp.register_tools(self)
            mcp.register_events(self)

        self.rpc("bots.list", {}, on_bots)
        mcp.register_resources(self)
        self.orchestrator.initialize()
        self.sync_session_tags(force=True)
        self.group_changed()
        self.sync_view_context(*self.selected_group())

    def selected_group(self):
        group = self.store.get_group(self.group_id, self.topic_id) if self.group_id else None
        members = self.store.list_members(self.group_id, topic_id=self.topic_id) if group else []
        return group, members

    def sync_view_context(self, group, members):
        self.context_dirty = False
        workspace_id = group["workspace_id"] if group and group["workspace_id"] in self.workspaces else None
        runner_ids = list(dict.fromkeys(member["runner_id"] for member in members))
        session_id = None
        # 主线仍是群聊。只有单成员或具体并发槽位才对应一个确定的话题会话。
        if self.member_filter:
            member_id, slot = self.member_filter
            member = next((m for m in members if m["id"] == member_id), None)
            if not member or (slot is not None and (
                member["max_concurrency"] == 1 or slot > member["max_concurrency"]
            )):
                self.view_mode = "all"
                self.member_filter = None
                self._reset_main_page()
            elif workspace_id and (slot is not None or member["max_concurrency"] == 1):
                execution = member if slot is None else self.store.get_execution(member_id, slot, topic_id=self.topic_id)
                session = self.sessions.get(execution["session_id"]) if execution else None
                if session and session.get("workspace_id") == workspace_id:
                    session_id = session["id"]
        context = {"workspace_id": workspace_id, "session_id": session_id, "runner_ids": runner_ids}
        if context != self.view_context:
            self.view_context = context
            self.rpc("app.set_view_context", context)
        topic_id = self.topic_id if group else None
        sessions, paths = self.store.topic_scope(group["id"], topic_id) if topic_id else ([], [])
        scope = {
            "scope_id": f"topic:{topic_id}" if topic_id else None,
            "workspace_id": workspace_id, "session_ids": sessions, "artifact_paths": paths,
        }
        if scope != self.view_scope:
            self.view_scope = scope
            self.rpc("app.set_view_scope", scope)

    def update_settings(self, values):
        self.settings.update((key, values[key]) for key in DEFAULT_SETTINGS.keys() & values.keys())

    def group_changed(self, group_id=None):
        # 侧栏也反映未读和后台接力状态。
        self.needs_render = True
        if group_id is None or group_id == self.group_id:
            self.context_dirty = True
            self.dirty_slots.update(("main_view", "main_header", "header_tools", "right_panel", "popover", "modal"))

    def message_changed(self, group_id, message_id):
        if self.visible and group_id == self.group_id and message_id in self.displayed:
            self.patch_ids.add(message_id)

    def received(self, group_id, topic_id):
        if topic_id != self.topic_id or not self.visible:
            self.store.add_topic_unread(topic_id)
        self.group_changed(group_id)

    def on_lead_message(self, group_id, topic_id, message, member):
        self.store.bump_group_lead_activity(group_id)
        self.received(group_id, topic_id)
        name = execution_name(member, message.get("instance_slot"))
        payload = {"group_id": group_id, "topic_id": topic_id}
        if session_id := message.get("session_id"):
            payload["session_id"] = session_id
        content = message["content"].strip()
        params = {
            "title": f"{name} 发来消息",
            "body": content.splitlines()[0][:120] if content else "[图片]",
            "action_id": "open_group", "payload": payload,
            "suppress_when_view_active": group_id == self.group_id and topic_id == self.topic_id,
        }
        if subtitle := self.store.message_subtitle(topic_id, name):
            params["subtitle"] = subtitle

        def notified(ok, _result, error):
            if not ok and error.get("code") != "unavailable":
                self.log("warning", error.get("message", "群聊消息提醒失败"))

        self.rpc("app.notify", params, notified)

    def track_session_unread(self, group_id, session_id, request_id, *, read_if_visible):
        binding = self.store.session_bindings.get(session_id)
        if session_id not in self.sessions or binding is None:
            return
        topic_id = binding[0]
        self.unread_clears.pop(session_id, None)
        self.dirty_unread_sessions.setdefault(topic_id, {})[session_id] = request_id
        if read_if_visible:
            self.clear_session_unread(group_id, session_id, topic_id=topic_id, only_visible=True)

    def forget_session_unread(self, session_id):
        self.unread_clears.pop(session_id, None)
        for topic_id, pending in list(self.dirty_unread_sessions.items()):
            pending.pop(session_id, None)
            if not pending:
                self.dirty_unread_sessions.pop(topic_id)

    def clear_session_unread(self, group_id, session_id=None, *, topic_id=None, only_visible=False,
                             expected_request_id=None):
        topic_id = topic_id or self.store.get_group(group_id)["topic_id"]
        if only_visible and not (self.visible and self.topic_id == topic_id):
            return
        pending = self.dirty_unread_sessions.get(topic_id)
        if not pending or (expected_request_id is not None and pending.get(session_id) != expected_request_id):
            return
        active = self.store.active_group_session_ids(group_id, topic_id=topic_id) & self.sessions.keys()
        for sid in pending.keys() - active:
            pending.pop(sid)
        targets = sorted(pending) if session_id is None else pending.keys() & {session_id}
        for sid in targets:
            request_id = pending.pop(sid)
            clear = object()
            self.unread_clears[sid] = clear

            def cleared(ok, _result, _error, sid=sid, request_id=request_id, clear=clear):
                # 后续轮次、会话解绑或更新的追踪记录会使旧回执失效。
                if self.unread_clears.get(sid) is clear:
                    self.unread_clears.pop(sid)
                    if not ok:
                        self.dirty_unread_sessions.setdefault(topic_id, {})[sid] = request_id

            params = {"session_id": sid, "unread": False}
            if request_id is not None:
                params["unread_request_id"] = request_id
            self.rpc("core.update_session", params, cleared)

        if not pending:
            self.dirty_unread_sessions.pop(topic_id)

    def session_tags_changed(self):
        self.session_tags_dirty = True
        self.context_dirty = True

    def generate_topic_title(self, group_id, topic_id, text):
        # 宿主异步生成，回包和手动重命名在同一事件循环中串行处理。
        def generated(ok, result, _error):
            title = result.get("title") if ok and isinstance(result, dict) else None
            if not isinstance(title, str) or not title.strip():
                return
            if self.store.apply_generated_title(group_id, topic_id, title.strip()):
                self.session_tags_changed()
                self.needs_render = True
                if group_id == self.group_id:
                    self.dirty_slots.add("main_header")

        def configured(ok, result, _error):
            if ok and isinstance(result, dict) and result.get("enabled") is True:
                self.rpc("core.generate_session_title", {
                    "text": text, "apply": False, "max_chars": 20,
                }, generated)

        self.rpc("core.get_title_generation_config", {}, configured)

    def sync_session_tags(self, *, force=False):
        self.session_tags_dirty = False
        tags = []
        bindings = self.store.session_tags()
        for session_id, tag in bindings.items():
            tags.append({
                "session_id": session_id,
                "item": {
                    "id": "agent-group",
                    "label": tag["label"],
                    "tooltip": f"群聊：{tag['label']}",
                    "icon": "messages-square",
                    "tone": "info",
                    "action_id": "open_group",
                    "payload": {"group_id": tag["group_id"], "topic_id": tag["topic_id"]},
                },
            })
        self.rpc("ui.set_session_tags", {"tags": tags})
        self.sync_session_notifications(force=force, bindings=bindings)

    def sync_session_notifications(self, force=False, *, bindings=None):
        requests = self.orchestrator._group_requests
        if requests and bindings is None:
            bindings = self.store.session_tags()
        items = []
        for sid, (group_id, request_id) in sorted(requests.items()):
            tag = bindings.get(sid)
            if not tag or tag["group_id"] != group_id:
                continue
            item = {"session_id": sid, "request_id": request_id}
            if tag["is_lead"]:
                topic_id = tag["topic_id"]
                item.update(
                    action_id="open_group",
                    payload={"group_id": group_id, "topic_id": topic_id, "session_id": sid},
                    suppress_events=["completed"],
                    suppress_when_view_active=group_id == self.group_id and topic_id == self.topic_id,
                )
                if subtitle := tag["label"].strip():
                    item["subtitle"] = subtitle
            else:
                item["suppress_events"] = ["completed", "failed", "question", "approval"]
            items.append(item)
        if not force and items == self.notification_items:
            return
        self.notification_items = items

        def synced(ok, _result, _error):
            if not ok and self.notification_items is items:
                self.notification_items = None

        self.rpc("ui.set_session_notifications", {"items": items}, synced)

    def update_app(self, state):
        self.active_workspace_id = state.get("active_workspace_id")
        if "active_view" in state and "main_view" not in self.slot_visibility:
            self.set_visible(state["active_view"] == "plugin:agent-group")

    def set_visible(self, visible):
        if visible == self.visible:
            return
        self.visible = visible
        if visible and self.group_id:
            self.store.mark_topic_read(self.topic_id)
            self.clear_session_unread(self.group_id, topic_id=self.topic_id)
            self.group_changed()
        self.dirty_slots.update(("main_view", "main_header", "header_tools"))
        if not visible:
            self.patch_ids.clear()
            self.displayed.clear()
            self.composer_actions_dirty = False

    def _reset_main_page(self, *, new_context=False):
        self.before_id = None
        self.current_limit = PAGE_SIZE
        self.current_byte_capped = False
        self.oldest_displayed = None
        if new_context:
            self.reading_revision = 0
        else:
            self.next_reading_revision += 1
            self.reading_revision = self.next_reading_revision

    def select_group(self, group_id, topic_id=None, *, discard_current=False):
        group = self.store.get_group(group_id, topic_id) if group_id else None
        if group:
            topic_id = group["topic_id"]
            if group["active_topic_id"] != topic_id:
                self.store.select_topic(group_id, topic_id)
        else:
            topic_id = None
        if (group_id, topic_id) != (self.group_id, self.topic_id):
            if self.group_id and not discard_current:
                key = (self.group_id, self.topic_id)
                self.main_pages[key] = MainPage(
                    self.before_id, self.current_limit, self.current_byte_capped,
                    self.oldest_displayed, self.view_mode, self.member_filter, self.reading_revision,
                    self.reply_to_msg_id, self.composer_draft,
                )
                self.main_pages.move_to_end(key)
            page = self.main_pages.pop((group_id, topic_id), None)
            while len(self.main_pages) > RECENT_MAIN_PAGES:
                self.main_pages.popitem(last=False)
            if group_id != self.group_id:
                self.panel_tab = "canvas"
                self.panel_member_form = None
                self.panel_group_settings = {}
                self.panel_revision += 1
            if self.modal_kind is not None:
                self.reset_modal(keep_canvas=self.slot_visibility.get("modal"))
                self.rpc("ui.set_modal", {"open": False})
            self.archive = HistoryView()
            self.quick_draft = ""
            self.quick_busy = False
            self.quick_revision += 1
            self.relay_page = 0
            self.roster_page = 0
            self.decision_picks.clear()
            self.group_id, self.topic_id = group_id, topic_id
            self.sync_session_notifications()
            self.control_index = 0
            self.patch_ids.clear()
            self.displayed.clear()
            self.composer_busy = self.composer_actions_dirty = False
            self.composer_revision += 1
            if page:
                self.before_id = page.before_id
                self.current_limit = page.current_limit
                self.current_byte_capped = page.byte_capped
                self.oldest_displayed = page.oldest_displayed
                self.view_mode = page.view_mode
                self.member_filter = page.member_filter
                self.reading_revision = page.reading_revision
                self.reply_to_msg_id = page.reply_to_msg_id
                self.composer_draft = page.composer_draft
            else:
                self.view_mode = "all"
                self.member_filter = None
                self.reply_to_msg_id = None
                self.composer_draft = ""
                self._reset_main_page(new_context=True)
            self.composer_initial_value = self.composer_draft
        if topic_id and self.visible:
            self.store.mark_topic_read(topic_id)
            self.clear_session_unread(group_id, topic_id=topic_id)
        self.group_changed()

    def _slice_page(self, page, *, remaining_bytes=PAGE_CONTENT_BYTES, allow_empty=False):
        start = len(page)
        byte_capped = False
        for message in reversed(page):
            size = len(json.dumps(message["content"], ensure_ascii=False).encode("utf-8"))
            if size > remaining_bytes and (allow_empty or start < len(page)):
                byte_capped = True
                break
            remaining_bytes -= size
            start -= 1
        return page[start:], byte_capped, remaining_bytes

    def _slice_messages(
        self, group_id, *, topic_id, after_id=0, before_id=None, limit=PAGE_SIZE,
        remaining_bytes=PAGE_CONTENT_BYTES, allow_empty=False, message_filter=None,
    ):
        page = self.store.list_messages(
            group_id, topic_id=topic_id, after_id=after_id, before_id=before_id, limit=limit, latest=True,
            message_filter=message_filter,
        )
        messages, byte_capped, remaining_bytes = self._slice_page(
            page, remaining_bytes=remaining_bytes, allow_empty=allow_empty,
        )
        oldest_id = messages[0]["id"] if messages else before_id
        earlier_count = 0
        if oldest_id is not None:
            earlier_count = self.store.count_messages(
                group_id, topic_id=topic_id, after_id=after_id, before_id=oldest_id,
                include_system=message_filter is not None, message_filter=message_filter,
            )
        return messages, earlier_count, byte_capped, remaining_bytes

    def _composer_target(self, group, members_by_id, reply_to):
        if reply_to and reply_to["sender_type"] == "member":
            member = members_by_id.get(reply_to["sender_id"])
            if member:
                slot = None if member["max_concurrency"] == 1 else (reply_to["instance_slot"] or 1)
                if slot is None or slot <= member["max_concurrency"]:
                    return member, slot, True
        if self.member_filter:
            member_id, slot = self.member_filter
            if member := members_by_id.get(member_id):
                return member, slot, False
        return members_by_id.get(group["lead_member_id"]), None, False

    def display_message(self, message):
        session = self.sessions.get(message["session_id"], {})
        return {
            **message,
            "model": session.get("model"),
        }

    def render_views(self, sidebar, selection):
        main_visible = self.visible and "main_view" in self.dirty_slots
        header_visible = self.slot_visibility.get("main_header", self.visible) and "main_header" in self.dirty_slots
        tools_visible = self.slot_visibility.get("header_tools", self.visible) and "header_tools" in self.dirty_slots
        surfaces = {slot: entry for slot, entry in self.surfaces.items() if slot in self.dirty_slots}
        if self.modal_kind != "canvas":
            surfaces.pop("modal", None)
        panel_visible = "right_panel" in surfaces and self.panel_tab != "canvas"
        show_history = "modal" in surfaces or ("right_panel" in surfaces and not panel_visible)
        group, members = None, []
        if main_visible or header_visible or tools_visible or surfaces:
            group, members = selection or self.selected_group()
        topics, topic_states, active_ids = [], {}, set()
        if sidebar or header_visible or tools_visible:
            groups = self.store.list_groups() if sidebar else ([group] if group else [])
            for item in groups:
                item_topics = self.store.list_topics(item["id"], status="active")
                for topic in item_topics:
                    tone = self.orchestrator.topic_activity(item["id"], topic["id"])
                    if tone:
                        active_ids.add(item["id"])
                    if item["id"] == self.group_id:
                        topic_states[topic["id"]] = tone
                if item["id"] == self.group_id:
                    topics = item_topics
        rules = self.settings | group["rules"] if group else self.settings
        executions, member_states = [], {}
        topic_id = self.topic_id
        if group:
            executions = self.orchestrator.group_executions(self.group_id, members, topic_id=topic_id)
            member_states = {
                execution_key(member["id"], member.get("instance_slot")): {
                    **self.orchestrator.member_state(member), "session_id": member["session_id"],
                }
                for member in executions
            }
        queue_items = []
        queued_keys = set()
        if main_visible or surfaces:
            for member in members:
                for entry in self.orchestrator.queued_for_member(self.group_id, member["id"], topic_id=topic_id):
                    if surfaces:
                        queued_keys.add(execution_key(member["id"], entry["instance_slot"]))
                    if main_visible:
                        trigger = self.store.get_message(entry["trigger_msg_id"]) if entry["trigger_msg_id"] else None
                        queue_items.append({**entry, "trigger": trigger})

        if main_visible and group:
            members_by_id = {member["id"]: member for member in members}
            message_filter = None
            hidden_replies = 0
            if self.view_mode == "main":
                lead_id = group["lead_member_id"]
                predicate = "sender_type != 'member' OR (sender_id IS NOT NULL AND sender_id IS ?)"
                message_filter = predicate, (lead_id,)
                hidden_replies = self.store.connection.execute(
                    f"SELECT count(*) FROM group_messages WHERE topic_id = ? AND NOT ({predicate})",
                    (topic_id, lead_id),
                ).fetchone()[0]
            elif self.member_filter:
                member_id, slot = self.member_filter
                member = members_by_id[member_id]
                own_message = "sender_type = 'member' AND sender_id = ?"
                own_params = (member_id,)
                if slot is None:
                    names = [member["display_name"], "all"]
                    if member["max_concurrency"] > 1:
                        names.extend(execution_name(member, index) for index in range(1, member["max_concurrency"] + 1))
                else:
                    own_message += " AND instance_slot IS ?"
                    own_params = (*own_params, slot)
                    names = [execution_name(member, slot)]
                    if slot == 1:
                        names.extend((member["display_name"], "all"))
                name_params = ",".join("?" for _ in names)
                message_filter = (
                    f"""({own_message})
                    OR reply_to_msg_id IN (
                        SELECT id FROM group_messages WHERE topic_id = ? AND ({own_message})
                    )
                    OR id IN (
                        SELECT reply_to_msg_id FROM group_messages WHERE topic_id = ? AND ({own_message})
                    )
                    OR EXISTS (SELECT 1 FROM json_each(mentions_json) WHERE value IN ({name_params}))""",
                    (*own_params, topic_id, *own_params, topic_id, *own_params, *names),
                )

            remaining = PAGE_CONTENT_BYTES
            messages, earlier_count, self.current_byte_capped, remaining = self._slice_messages(
                self.group_id, topic_id=topic_id, before_id=self.before_id,
                limit=self.current_limit, remaining_bytes=remaining, message_filter=message_filter,
            )
            self.oldest_displayed = messages[0]["id"] if messages else None
            earlier_message = None
            if earlier_count:
                previous = self.store.list_messages(
                    self.group_id, topic_id=topic_id, before_id=self.oldest_displayed or self.before_id,
                    limit=1, latest=True, message_filter=message_filter,
                )
                if previous:
                    earlier_message = previous[0]

            pinned_streaming = []
            if self.before_id is None:
                page_ids = {message["id"] for message in messages}
                streaming = self.store.list_streaming_messages(
                    self.group_id, topic_id=topic_id, message_filter=message_filter,
                )
                pinned_streaming, _, remaining = self._slice_page(
                    [message for message in streaming if message["id"] not in page_ids],
                    remaining_bytes=remaining, allow_empty=True,
                )

            visible = {message["id"]: message for message in (*messages, *pinned_streaming)}
            # 流式补丁沿用整页渲染的相邻关系，置顶回复区单独计算。
            self.displayed = {
                message["id"]: section[index - 1]["id"] if index else None
                for section in (messages, pinned_streaming)
                for index, message in enumerate(section)
            }
            references = {
                reply_id: visible.get(reply_id) or self.store.get_message(reply_id)
                for reply_id in {message["reply_to_msg_id"] for message in visible.values()} - {None}
            }

            reply_to = self.store.get_message(self.reply_to_msg_id) if self.reply_to_msg_id else None
            recipient, recipient_slot, reply_target = self._composer_target(group, members_by_id, reply_to)
            self.composer_busy = self.orchestrator.draft_targets_busy(
                group, self.composer_draft, members_by_id, reply_to, self.member_filter,
            )
            controls = self.orchestrator.controls_for_topic(self.group_id, topic_id)
            self.control_index %= len(controls) or 1
            main = ui.build_main_view(
                group, members, [self.display_message(message) for message in messages],
                member_states=member_states,
                controls=controls, active_control_index=self.control_index,
                composer_revision=self.composer_revision, composer_initial_value=self.composer_initial_value,
                reply_to=reply_to,
                recipient_name=execution_name(recipient, recipient_slot) if recipient else None,
                reply_target=reply_target, recipient_busy=self.composer_busy, follow_up_mode=rules["follow_up_mode"],
                referenced_messages=references, expanded_messages=self.expanded_messages,
                earlier_count=earlier_count, has_later=self.before_id is not None,
                reading_revision=self.reading_revision,
                executions=executions,
                earlier_message=earlier_message, hidden_replies=hidden_replies,
                member_filter=self.member_filter, queue_items=queue_items, mainline=self.view_mode == "main",
                decisions=self.store.list_pending_decisions(self.group_id, topic_id), picks=self.decision_picks,
                pinned_streaming=[self.display_message(message) for message in pinned_streaming],
            )
        elif main_visible:
            self.displayed.clear()
            main = ui.build_main_view(None)

        templates = self.store.list_member_templates() if sidebar or panel_visible or self.modal_kind == "templates" else []
        if sidebar:
            badge = {"target": "rail", "count": 0, "dot": False}
            if self.settings["show_rail_badge"]:
                badge["count"] = sum(group["unread_count"] for group in groups)
                badge["dot"] = any(self.orchestrator.controls_for_group(group["id"]) for group in groups)
            self.send_render("ui.set_badge", badge)
            root = ui.build_left_sidebar(groups, self.workspaces, self.group_id, active_ids, len(templates), self.group_query)
            self.send_render("ui.render", {"slot": "left_sidebar", "root": root})
        if header_visible:
            root = ui.build_main_header(
                group, topics=topics, topic_states=topic_states,
                empty_topic_ids=self.store.empty_topic_ids(group["id"]) if group else set(),
            )
            self.send_render("ui.render", {"slot": "main_header", "root": root})
            self.dirty_slots.remove("main_header")
        if tools_visible:
            tools = ui.build_header_tools(
                group, members, active=topic_states.get(topic_id),
                view_active="view_options" in self.surfaces.values(),
                view_mode=self.view_mode, member_filter=self.member_filter,
            )
            self.send_render("ui.render", {"slot": "header_tools", "root": tools})
            self.dirty_slots.remove("header_tools")
        if main_visible:
            self.send_render("ui.render", {"slot": "main_view", "root": main})
            self.dirty_slots.remove("main_view")
        events = self.store.collaboration_events(topic_id) if group and (show_history or "popover" in surfaces) else []
        archive_body, archive_count = [], 0
        if group and (show_history or (panel_visible and self.panel_tab == "settings")):
            archive_count = self.store.archived_topic_count(self.group_id)
        if group and show_history:
            archive = self.archive
            if archive.topic_id:
                topic = self.store.get_topic(archive.topic_id)
                archive_body = ui.build_archive_page(group, topic, archive.anchor_id, *self.history_page(archive))
            else:
                query = archive.query.strip()
                senders = self.store.history_member_names(self.group_id)
                if archive.mode == "topics":
                    archives = self.store.archived_topics(self.group_id, query, archive.topic_limit + 1)
                else:
                    archives = self.store.archive_messages(self.group_id, query, archive.sender, archive.topic_limit + 1)
                archive_body = ui.build_archive_list(group, archive, archives, senders, archive_count)
        if group and surfaces:
            for key in queued_keys:
                state = member_states.setdefault(key, {})
                if state.get("status", "idle") == "idle":
                    state.update(status="queued", status_hint="排队中")
            for state in member_states.values():
                if state.get("status_hint") == "排队中":
                    state["status"] = "queued"
            latest = {execution_key(e["sender_id"], e["instance_slot"]): e for e in events
                      if e["sender_type"] == "member"}
            for key, message in latest.items():
                state = member_states.setdefault(key, {})
                if state.get("status", "idle") == "idle" and message["status"] == "failed":
                    state.update(status="failed", status_hint="失败")
                # 重置后仍可查看历史会话，但不能用历史消息恢复当前绑定。
                state["history_session_id"] = message["session_id"]
            # 并发成员的概览显示最需关注的槽位，明细仍按槽位独立呈现。
            priority = {"waiting": 4, "running": 3, "queued": 2, "failed": 1}
            for member in members:
                if member["max_concurrency"] == 1:
                    continue
                mid = member["id"]
                slots = [execution_key(mid, i) for i in range(1, member["max_concurrency"] + 1)]
                candidates = [member_states[k] for k in [mid, *slots] if k in member_states]
                if candidates:
                    member_states[mid] = max(candidates, key=lambda state: (
                        priority.get(state.get("status"), 0), state.get("context_percent") or 0,
                        bool(state.get("session_id")), bool(state.get("history_session_id")),
                    ))
        for slot in surfaces:
            if slot == "right_panel" and panel_visible:
                root = ui.build_right_panel(
                    group, members, workspaces=self.workspaces, runners=self.runners,
                    member_states=member_states, tab=self.panel_tab, member_form=self.panel_member_form,
                    group_settings=rules | self.panel_group_settings, revision=self.panel_revision,
                    context_warn_percent=rules["context_warn_percent"], templates=templates, archive_count=archive_count,
                )
            else:
                if group and slot == "modal":
                    self.quick_busy = self.orchestrator.draft_targets_busy(
                        group, self.quick_draft, {m["id"]: m for m in members}, None, self.member_filter,
                    )
                root = ui.build_view_options(
                    group, members, member_states, events, self.view_mode, self.member_filter, surface=slot,
                    threshold=rules["context_warn_percent"], archive=archive_body, runners=self.runners,
                    relay_page=self.relay_page, roster_page=self.roster_page, show_names=self.canvas_names,
                    executions=executions, quick_draft=self.quick_draft, quick_revision=self.quick_revision,
                    quick_busy=self.quick_busy, follow_up_mode=rules["follow_up_mode"],
                )
            self.send_render("ui.render", {"slot": slot, "root": root})
            self.dirty_slots.remove(slot)
        if self.modal_kind == "templates" and (sidebar or "modal" in self.dirty_slots):
            modal = ui.build_templates_modal(templates, self.runners, self.modal_template_form, self.modal_revision)
            self.render_modal_page(modal)
        elif self.modal_kind == "history" and (sidebar or "modal" in self.dirty_slots):
            self.render_history()

    def history_page(self, history):
        group_id, topic_id = self.group_id, history.topic_id
        if history.anchor_id is not None:
            anchor = self.store.get_message(history.anchor_id)
            older = self.store.list_messages(group_id, before_id=anchor["id"], limit=4, latest=True, topic_id=topic_id)
            newer = self.store.list_messages(group_id, after_id=anchor["id"], limit=4, topic_id=topic_id)
            # 保证命中消息始终保留，并优先保留紧邻的前后文。
            _, _, budget = self._slice_page([anchor])
            older, _, older_budget = self._slice_page(older, remaining_bytes=budget // 2, allow_empty=True)
            newer_budget = budget - (budget // 2 - older_budget)
            newer, _, _ = self._slice_page(newer[::-1], remaining_bytes=newer_budget, allow_empty=True)
            messages = [*older, anchor, *reversed(newer)]
        elif history.after_id is not None:
            newer = self.store.list_messages(group_id, after_id=history.after_id, limit=PAGE_SIZE, topic_id=topic_id)
            page, _, _ = self._slice_page(newer[::-1])
            messages = page[::-1]
        else:
            page = self.store.list_messages(group_id, before_id=history.before_id, limit=PAGE_SIZE, latest=True, topic_id=topic_id)
            messages, _, _ = self._slice_page(page)
        earlier = self.store.count_messages(group_id, before_id=messages[0]["id"], topic_id=topic_id) if messages else 0
        later = self.store.count_messages(group_id, after_id=messages[-1]["id"], topic_id=topic_id) if messages else 0
        return messages, earlier, later

    def render_history(self):
        history = self.history
        group_id = self.group_id
        topics = self.store.list_topics(group_id)
        topic = next((topic for topic in topics if topic["id"] == history.topic_id), None)
        if topic is None:
            sender_type = {"user": "user", "members": "member"}.get(history.sender)
            sender_name = None
            if history.sender.startswith("name:"):
                sender_type, sender_name = "member", history.sender[5:]
            if history.mode == "topics":
                entries = [self.store.topic_summary(entry) for entry in reversed(topics[-history.topic_limit:])]
                total = len(topics)
            else:
                matches, total = self.store.search_messages(
                    group_id, history.query, sender_type=sender_type, sender_name=sender_name,
                    limit=PAGE_SIZE, offset=history.search_offset,
                )
                entries = matches[::-1]
            root = ui.build_history_list(
                group_id, history, self.history_revision, self.store.history_member_names(group_id), entries, total,
                has_more_results=history.search_offset + len(entries) < total,
            )
        else:
            messages, earlier, later = self.history_page(history)
            references = {
                reply_id: self.store.get_message(reply_id)
                for reply_id in {message["reply_to_msg_id"] for message in messages} - {None}
            }
            root = ui.build_history_topic(
                group_id, topic, [self.display_message(message) for message in messages],
                self.store.list_members(group_id), references, history.expanded_messages,
                earlier=earlier, later=later, anchor_id=history.anchor_id,
            )
        self.render_modal_page(root)

    def render_modal_page(self, root):
        self.dirty_slots.discard("modal")
        if "modal" in self.surfaces:
            root = {"kind": "column", "grow": True, "children": [
                {"kind": "button", "action_id": "return_canvas", "label": "返回协作画布",
                 "icon": "arrow-left", "tone": "ghost", "size": "sm"},
                {"kind": "scroll", "grow": True, "children": [root]},
            ]}
        self.send_render("ui.render", {"slot": "modal", "root": root})

    def send_render(self, method, params):
        self.render_requests += 1

        def rendered(ok, _result, error):
            self.render_requests -= 1
            if not ok:
                if method == "ui.render_patch" and error.get("code") == "not_found":
                    self.group_changed()
                else:
                    self.log("warning", error.get("message", "群聊界面更新失败"))

        self.rpc(method, params, rendered)

    def flush_render(self):
        # 切换焦点无需等待前一批渲染回执。本轮渲染复用同一份成员快照。
        selection = self.selected_group() if self.context_dirty else None
        if selection:
            self.sync_view_context(*selection)
        if self.session_tags_dirty:
            self.sync_session_tags()
        if self.render_requests:
            return
        refresh_main = self.visible and "main_view" in self.dirty_slots
        refresh_header = any(self.slot_visibility.get(slot, self.visible) and slot in self.dirty_slots
                             for slot in ("main_header", "header_tools"))
        if (self.needs_render or refresh_main or refresh_header or self.dirty_slots.intersection(self.surfaces)
                or (self.modal_kind and "modal" in self.dirty_slots)):
            sidebar = self.needs_render
            self.needs_render = False
            if refresh_main:
                self.patch_ids.clear()
                self.composer_actions_dirty = False
            self.render_views(sidebar, selection)
        if self.render_requests or not self.visible:
            return
        if self.composer_actions_dirty:
            self.composer_actions_dirty = False
            group = self.store.get_group(self.group_id, self.topic_id)
            if group is not None:
                self.send_render("ui.render_patch", {
                    "slot": "main_view", "key": "composer-actions",
                    "node": ui.build_composer_send_actions(
                        group, self.composer_busy, group["rules"].get("follow_up_mode", self.settings["follow_up_mode"]),
                    ),
                })
        if self.patch_ids and self.clock() >= self.next_patch_at:
            self.next_patch_at = self.clock() + PATCH_INTERVAL
            patches, self.patch_ids = self.patch_ids, set()
            for message_id in sorted(patches):
                message = self.store.get_message(message_id)
                if message is None:
                    continue
                member = self.store.get_member(message["sender_id"]) if message["sender_type"] == "member" else None
                execution = self.store.get_execution(member["id"], message["instance_slot"], topic_id=message["topic_id"]) if member else None
                state = self.orchestrator.member_state(execution) if execution else None
                reply_id = message["reply_to_msg_id"]
                quoted = self.store.get_message(reply_id) if reply_id else None
                card = ui.build_message_card(
                    self.display_message(message), member, quoted, state,
                    expanded=message_id in self.expanded_messages,
                    previous_id=self.displayed.get(message_id),
                )
                self.send_render("ui.render_patch", {"slot": "main_view", "key": card["key"], "node": card})

    def wait_seconds(self):
        deadlines = []
        if self.visible and not self.render_requests and self.composer_actions_dirty:
            return 0.0
        if not self.render_requests and self.patch_ids:
            deadlines.append(self.next_patch_at)
        if self.next_watchdog_at is not None:
            deadlines.append(self.next_watchdog_at)
        if self.store:
            if (deadline := self.orchestrator.next_dispatch_deadline()) is not None:
                deadlines.append(deadline)
            if self.orchestrator.next_stream_flush_at is not None:
                deadlines.append(self.orchestrator.next_stream_flush_at)
        return max(0.0, min(deadlines) - self.clock()) if deadlines else None

    def poll_watchdog(self):
        now = self.clock()
        if not self.store:
            return
        self.orchestrator.expire_dispatches(now)
        deadline = self.orchestrator.next_stream_flush_at
        if deadline is not None and now >= deadline:
            try:
                self.store.flush_message_deltas()
            except sqlite3.OperationalError as error:
                code = getattr(error, "sqlite_errorcode", None)
                if code is None:
                    # Python 3.10 的 sqlite3 异常只提供错误消息。
                    locked = str(error).startswith(("database is locked", "database table is locked",
                                                    "database schema is locked"))
                else:
                    locked = (code & 0xff) in (sqlite3.SQLITE_BUSY, sqlite3.SQLITE_LOCKED)
                if not locked:
                    raise
                self.orchestrator.next_stream_flush_at = self.clock() + STREAM_FLUSH_INTERVAL
            else:
                self.orchestrator.next_stream_flush_at = None
        if not any(turn.started and not turn.cancelled for turn in self.orchestrator.turns.values()):
            self.next_watchdog_at = None
        elif self.next_watchdog_at is None:
            self.next_watchdog_at = now + WATCHDOG_INTERVAL
        elif now >= self.next_watchdog_at:
            self.next_watchdog_at = now + WATCHDOG_INTERVAL
            self.orchestrator.check_watchdog()

    def show_dialog(self, spec, submit):
        def done(ok, result, error):
            if not ok:
                self.toast(error.get("message", "无法打开表单"), "warning")
            elif result["submitted"]:
                try:
                    submit(result["values"])
                except (KeyError, ValueError) as exc:
                    self.toast(str(exc), "warning")

        self.rpc("ui.show_dialog", spec, done)

    def new_group(self):
        if not self.workspaces:
            self.toast("请先在 Tether 添加工作区", "warning")
            return

        def create(values):
            workspace_id = values["workspace_id"]
            if workspace_id not in self.workspaces:
                raise ValueError("请选择可用的工作区")
            group = self.store.create_group(values["name"], workspace_id, description="")
            self.select_group(group["id"])
            mcp.register_resources(self)
            self.switch_panel_tab("members")
            self.set_surface(True, "panel")

        self.show_dialog(
            ui.group_dialog(self.workspaces, self.active_workspace_id),
            create,
        )

    def set_surface(self, opened, mode):
        def updated(ok, _result, error):
            if not ok:
                self.toast(error.get("message", "无法切换群聊面板"), "warning")

        self.rpc("ui.set_surface", {"entry_id": "view_options", "open": opened, "mode": mode}, updated)

    def switch_panel_tab(self, tab):
        if tab not in ("canvas", "members", "settings") or tab == self.panel_tab:
            return
        self.panel_tab = tab
        if tab == "settings" and not self.panel_group_settings:
            group = self.store.get_group(self.group_id) if self.group_id else None
            if group:
                self.panel_group_settings = {
                    "workspace_id": group["workspace_id"],
                    "name": group["name"],
                    "avatar": group["avatar"],
                    "avatar_seed_custom": self._avatar_seed_is_custom(
                        "group", group["avatar"], group["name"], group["id"],
                    ),
                }
        self.dirty_slots.add("right_panel")

    @staticmethod
    def _avatar_seed_is_custom(scope, avatar, name, entity_id=""):
        return not avatars.is_default_seed(scope, avatar["seed"], name, entity_id)

    @staticmethod
    def _avatar_for_save(avatar, custom, scope, name, fallback_id=""):
        if custom:
            return avatar
        seed = avatars.seed_for_name(scope, name, fallback_id)
        if seed == avatar["seed"]:
            return avatar
        return {**avatar, "seed": seed}

    @staticmethod
    def default_member_model(runner):
        models = runner.get("detected_models", ())
        default = runner.get("default_model")
        return models[0] if models and default not in models else default

    def blank_member_form(self, scope="member"):
        available = [runner for runner in self.runners.values() if runner["available"]]
        runner = next((item for item in available if item.get("detected_models")), available[0] if available else {})
        model = self.default_member_model(runner)
        new_id = uuid.uuid4().hex
        return {
            "new_id": new_id, "avatar": avatars.default(scope, "", new_id),
            "avatar_seed_custom": False,
            "runner_id": runner.get("id"), "model": model,
            "thinking_level": ui.member_max_thinking_level(runner, model, None),
            "service_tier": None, "role_prompt": "",
            "is_lead": False, "permission_mode": None, "max_concurrency": 1,
        }

    def open_member_form(self, member=None):
        self.switch_panel_tab("members")
        if member is not None:
            self.panel_member_form = {
                **member,
                "avatar_seed_custom": self._avatar_seed_is_custom(
                    "member", member["avatar"], member["display_name"], member["id"],
                ),
            }
        else:
            self.panel_member_form = self.blank_member_form()
        self.panel_revision += 1

    def reset_modal(self, *, keep_canvas=False):
        if self.modal_kind == "history":
            self.history_revision += 1
        self.modal_template_form = None
        self.history = None
        # 切换话题时关闭发起端弹窗，其余挂载端仍应收到新话题，直到最后一个槽位卸载。
        if keep_canvas and "modal" in self.surfaces:
            self.modal_kind = "canvas"
            self.dirty_slots.add("modal")
        else:
            self.surfaces.pop("modal", None)
            self.modal_kind = None
            self.dirty_slots.discard("modal")

    def open_modal(self, kind, title, size):
        self.modal_kind = kind
        self.dirty_slots.add("modal")
        # 保留宿主记录的升格来源，内页只替换内容，不用普通弹窗覆盖全屏。
        if "modal" in self.surfaces:
            return

        def opened(ok, _result, error):
            if not ok and self.modal_kind == kind:
                self.reset_modal()
                self.toast(error.get("message", f"无法打开{title}"), "warning")

        self.rpc("ui.set_modal", {"open": True, "title": title, "size": size}, opened)

    def open_templates_modal(self):
        if self.modal_kind == "history":
            self.history = None
            self.history_revision += 1
        self.open_modal("templates", "成员模版", "md")

    def open_template_form(self, *, template=None, member=None):
        if template is not None:
            self.modal_template_form = {
                **template,
                "display_name": template["name"],
                "avatar_seed_custom": self._avatar_seed_is_custom(
                    "template", template["avatar"], template["name"], template["id"],
                ),
            }
        elif member is not None:
            self.modal_template_form = {key: member[key] for key in MEMBER_CONFIG_FIELDS}
            self.modal_template_form.update(
                display_name=member["display_name"],
                avatar=member["avatar"],
                avatar_seed_custom=self._avatar_seed_is_custom(
                    "member", member["avatar"], member["display_name"], member["id"],
                ),
            )
        else:
            self.modal_template_form = self.blank_member_form("template")
        self.modal_revision += 1

    def clean_avatars(self):
        try:
            self.store.clean_avatars((self.panel_member_form, self.modal_template_form, self.panel_group_settings))
        except OSError:
            self.log("warning", "部分未使用的头像暂时无法清理")

    def edit_avatar(self, action, slot, payload, origin):
        def target():
            if slot == "modal" and self.modal_kind == "templates":
                return self.modal_template_form, self.modal_revision
            if slot == "right_panel" and self.panel_tab != "canvas" and slot in self.surfaces:
                form = self.panel_group_settings if self.panel_tab == "settings" else self.panel_member_form
                return form, self.panel_revision
            return None, None

        form, revision = target()
        if not form or payload.get("revision", revision) != revision:
            return
        avatar = form["avatar"]
        # source 是控件来源，不能用客户端可指定的 slot 或 payload 判断设备。
        if action == "avatar_pick" and origin != "desktop":
            self.toast("请在桌面端选择本机图片", "warning")
            return
        form.pop("avatar_pick", None)
        if action == "avatar_pick":
            token = form["avatar_pick"] = object()
            group_id = self.group_id

            def picked(ok, result, error):
                current, rev = target()
                if (current is not form or rev != revision or self.group_id != group_id
                        or form.get("avatar_pick") is not token):
                    return
                del form["avatar_pick"]
                if not ok:
                    self.toast(error.get("message", "无法选择头像图片"), "warning")
                    return
                if not result.get("paths"):
                    return
                try:
                    src = self.store.import_avatar(result["paths"][0])
                except (ValueError, OSError) as exc:
                    self.toast(str(exc) if isinstance(exc, ValueError) else "无法读取或保存头像图片", "warning")
                    return
                form["avatar"] = {**avatar, "src": src}
                self.group_changed()

            self.rpc("ui.pick_path", {"files": True, "multiple": False, "prompt": "选择头像图片"}, picked)
            return
        if action == "avatar_variant":
            if payload["value"] not in tuple(avatars.VARIANTS):
                return
            form["avatar"] = {"variant": payload["value"], "seed": avatar["seed"]}
        elif action == "avatar_roll":
            form["avatar"] = {"variant": avatar["variant"], "seed": uuid.uuid4().hex}
            form["avatar_seed_custom"] = True
        elif action == "avatar_restore":
            form["avatar"] = {"variant": avatar["variant"], "seed": avatar["seed"]}
        self.group_changed()

    def save_member(self, group_id, inputs):
        form = self.panel_member_form
        if form.get("saving"):
            return
        member_id = form.get("id")
        current = self.store.get_member(member_id) if member_id else None
        if member_id and (not current or current["group_id"] != group_id):
            raise ValueError("该成员已移除，请返回成员列表后重试")

        changes = {key: form[key] for key in MEMBER_CONFIG_FIELDS}
        changes.update(display_name=inputs["mf_display_name"], role_prompt=inputs["mf_role_prompt"])
        avatar = self._avatar_for_save(
            form["avatar"], form.get("avatar_seed_custom", False),
            "member", changes["display_name"], member_id or form.get("new_id") or "",
        )
        if current and all(current[k] == v for k, v in changes.items()) and avatar != current["avatar"]:
            self.store.update_member(member_id, avatar=avatar)
        else:
            self.apply_member_changes(group_id, current, changes, from_panel=True,
                                      avatar=avatar, new_id=form.get("new_id"))
        self.clean_avatars()
        if self.panel_member_form is form:
            self.panel_member_form = None

    def validate_member_selection(self, current, patch, *, from_panel=False):
        changes = {key: current[key] for key in MEMBER_CONFIG_FIELDS | {"display_name"}} if current else {}
        changes.update(patch)
        runner_id = changes["runner_id"]
        runner = self.runners.get(runner_id, {})
        if current and runner_id != current["runner_id"] and "model" not in patch:
            changes["model"] = self.default_member_model(runner)
        model = changes["model"]
        same_runner_model = current and (runner_id, model) == (current["runner_id"], current["model"])
        if current and not same_runner_model:
            if "thinking_level" not in patch:
                changes["thinking_level"] = ui.member_max_thinking_level(runner, model, current["thinking_level"])
            if "service_tier" not in patch and ui.is_service_tier_unavailable(runner, model, current["service_tier"]):
                changes["service_tier"] = None

        thinking = changes["thinking_level"]
        levels = ui.member_thinking_levels(runner, model)
        # 表单总是提交全部字段，MCP 显式指定的选项即使与旧值相同也需要校验。
        explicit = set() if from_panel else patch.keys() & MEMBER_SELECTION_FIELDS
        if not same_member_selection(changes, current) or explicit:
            if not runner.get("available"):
                raise ValueError("请选择可用的执行器")
            if (not same_runner_model or "model" in explicit) and ui.is_model_unavailable(runner, model):
                raise ValueError(ui.UNAVAILABLE_MODEL_MESSAGE)
            if "model" in explicit and model and not runner.get("detected_models") and model != runner.get("default_model"):
                raise ValueError(ui.UNAVAILABLE_MODEL_MESSAGE)
            if thinking and thinking not in levels:
                raise ValueError("所选模型不支持该思考档位")
            if ui.is_service_tier_unavailable(runner, model, changes["service_tier"]):
                raise ValueError(ui.UNAVAILABLE_SERVICE_TIER_MESSAGE)
        if levels and not thinking and (from_panel or explicit):
            raise ValueError(ui.MISSING_MAX_THINKING_MESSAGE)

        return changes

    def apply_member_changes(self, group_id, current, patch, *, from_panel=False, strict_idle=False, avatar=None, new_id=None):
        changes = self.validate_member_selection(current, patch, from_panel=from_panel)
        sessions_reset = False
        if current:
            member_id = current["id"]
            changed = {key for key, value in changes.items() if value != current[key]}
            maximum = changes["max_concurrency"]
            instances_kept = changed <= {"max_concurrency"} and min(maximum, current["max_concurrency"]) > 1
            affected = [current]
            if changes["is_lead"] and not current["is_lead"]:
                previous_lead = self.store.get_group(group_id)["lead_member_id"]
                if previous_lead:
                    affected.append(self.store.get_member(previous_lead))
            executions = self.orchestrator.group_executions(
                group_id, affected, all_topics=True, include_unused=True,
            )
            if (strict_idle or changed) and any(
                (strict_idle or not instances_kept or execution.get("instance_slot") > maximum)
                and self.orchestrator.member_state(execution, live=True)["status"] != "idle"
                for execution in executions
            ):
                raise ValueError("该成员有受影响的实例正在运行或等待处理，请先停止对应实例")

            bound_before = {
                execution["session_id"] for execution in executions
                if execution["id"] == member_id and execution["session_id"]
            }
            options_changed = changed & {"thinking_level", "service_tier", "permission_mode"}
            delegation_updates = []
            session_updates = []
            if not changed.intersection({"runner_id", "model"}) and options_changed:
                thinking = changes["thinking_level"]
                levels = ui.member_thinking_levels(self.runners.get(changes["runner_id"], {}), changes["model"])
                for execution in executions:
                    if execution["id"] != member_id or not (execution_id := execution.get("instance_id")):
                        continue
                    if thinking != current["thinking_level"]:
                        delegated = ui.clamp_thinking_level(execution["delegated_thinking_level"], thinking, levels)
                        delegation_updates.append((delegated if delegated != thinking else None, execution_id))
                    if (session_id := execution["session_id"]) in self.sessions:
                        session_updates.append(session_id)

            member = self.store.update_member(member_id, delegation_updates=delegation_updates, avatar=avatar, **changes)
            changed_fields = sorted(key for key in changes if member[key] != current[key])
            if not from_panel and not changed_fields:
                return {"member": member, "changed_fields": [], "sessions_reset": False}

            # 存储层已刷新全话题绑定，缩容时槽位编号变化不代表会话被重置。
            bound_after = {
                sid for sid in bound_before if (binding := self.store.session_bindings.get(sid))
                and binding[1] == member_id
            }
            sessions_reset = bool(bound_before - bound_after)
            for session_id in session_updates:
                if session_id in bound_after:
                    self.orchestrator.sync_session_options(session_id)
            self.orchestrator.member_changed(member_id, group_id)
            if not from_panel and group_id == self.group_id and self.panel_member_form:
                if any(item["id"] == self.panel_member_form.get("id") for item in affected):
                    self.panel_member_form = None
                    self.panel_revision += 1
        else:
            member = self.store.add_member(group_id, avatar=avatar, new_id=new_id, **changes)
            changed_fields = sorted(changes)
        self.sync_session_tags()
        self.group_changed(group_id)
        return {
            "member": member,
            "changed_fields": changed_fields,
            "sessions_reset": sessions_reset,
        }

    def save_group_settings(self, group_id, inputs):
        settings = self.panel_group_settings
        group = self.store.get_group(group_id)
        workspace_id = settings["workspace_id"]
        if workspace_id != group["workspace_id"]:
            if workspace_id not in self.workspaces:
                raise ValueError("请选择可用的工作区")
            if self.store.group_session_ids(group_id):
                raise ValueError("已创建成员会话的群聊无法更换工作区")
        rules = group["rules"].copy()
        if "follow_up_mode" in settings:
            rules["follow_up_mode"] = settings["follow_up_mode"]
        for key, minimum, maximum, label in (
            ("context_warn_percent", 50, 95, "上下文预警阈值须为 50 到 95 的整数"),
            ("watchdog_idle_seconds", 30, None, "模型超时须为至少 30 秒的整数"),
            ("watchdog_tool_seconds", 30, None, "工具超时须为至少 30 秒的整数"),
        ):
            value = inputs[f"gs_{key}"].strip()
            if not value.isdecimal():
                raise ValueError(label)
            number = int(value)
            if number == self.settings[key] and key not in rules:
                continue
            if number < minimum or (maximum is not None and number > maximum):
                raise ValueError(label)
            rules[key] = number
        avatar = settings.get("avatar")
        if avatar is not None:
            avatar = self._avatar_for_save(
                avatar, settings.get("avatar_seed_custom", False),
                "group", inputs["gs_name"], group_id,
            )
        self.store.update_group(group_id, name=inputs["gs_name"], workspace_id=workspace_id, rules=rules,
                                avatar=avatar)
        settings["name"] = inputs["gs_name"].strip()
        settings.pop("numbers", None)
        if avatar is not None:
            settings["avatar"] = avatar
        settings.pop("avatar_pick", None)
        self.clean_avatars()
        self.sync_session_tags()
        mcp.register_resources(self)
        self.toast("群设置已保存", "success")

    def open_session(self, session_id, *, sync_options=True):
        if not session_id or session_id not in self.sessions:
            self.toast("原会话已不可用", "warning")
            return

        def opened(ok, _result, error):
            if not ok:
                self.toast(error.get("message", "无法打开原会话"), "warning")

        def navigate():
            self.rpc("app.navigate", {"view": "command", "session_id": session_id}, opened)

        if sync_options and self.store.member_for_session(session_id):
            self.orchestrator.sync_session_options(session_id, navigate)
        else:
            navigate()

    def open_group(self, payload):
        def fallback(message="目标群聊或话题已不可用"):
            session_id = payload.get("session_id")
            if isinstance(session_id, str) and session_id.strip():
                self.open_session(session_id, sync_options=False)
            else:
                self.toast(message, "warning")

        group_id = payload.get("group_id")
        try:
            group = self.store.get_group(group_id) if isinstance(group_id, str) and group_id else None
        except ValueError:
            group = None
        if not group or group["archived"]:
            fallback()
            return
        topic_id = payload.get("topic_id")
        if topic_id:
            topic = self.store.get_topic(topic_id) if isinstance(topic_id, str) else None
            if not topic or topic["group_id"] != group["id"]:
                fallback()
                return
            if topic["status"] != "active":
                try:
                    self.store.reopen_topic(group["id"], topic_id)
                except ValueError:
                    fallback()
                    return
        self.select_group(group["id"], topic_id)
        self.sync_view_context(*self.selected_group())

        def navigated(ok, _result, error):
            if not ok:
                fallback(error.get("message") or "无法打开目标群聊")

        self.rpc("app.navigate", {"view": "plugin:agent-group"}, navigated)

    def handle_history_action(self, action, payload):
        history = self.history
        group_id = self.group_id
        if action in (f"history_query_{self.history_revision}", "history_search"):
            history.query = payload.get("inputs", {}).get("history-query", payload.get("value", "")).strip()
            history.mode = "search"
            history.search_offset = 0
        elif action == "history_clear":
            self.history = HistoryView(topic_limit=history.topic_limit)
            self.history_revision += 1
        elif action == "history_sender":
            history.sender = payload["value"]
            history.mode = "search"
            history.search_offset = 0
        elif action == "history_mode":
            history.mode = payload["value"]
        elif action == "history_more_topics":
            history.topic_limit += TOPICS_PAGE_SIZE
        elif action == "history_next_results":
            history.search_offset += PAGE_SIZE
        elif action == "history_prev_results":
            history.search_offset = max(0, history.search_offset - PAGE_SIZE)
        elif action == "history_continue":
            topic_id = payload["topic_id"]
            self.store.reopen_topic(group_id, topic_id)
            self.select_group(group_id, topic_id)
            if self.modal_kind == "history":
                self.reset_modal(keep_canvas=self.slot_visibility.get("modal"))
                self.rpc("ui.set_modal", {"open": False})
            return
        elif action == "history_open_topic":
            anchor_id = payload.get("msg_id")
            if anchor_id is not None:
                anchor = self.store.get_message(anchor_id)
                if anchor is None or anchor["topic_id"] != payload["topic_id"]:
                    return
            history.topic_id = payload["topic_id"]
            history.anchor_id = anchor_id
            history.before_id = history.after_id = None
        elif action in ("history_earlier", "history_later"):
            history.anchor_id = None
            history.before_id = payload["cursor"] if action == "history_earlier" else None
            history.after_id = payload["cursor"] if action == "history_later" else None
        elif action == "history_back":
            history.topic_id = None
        elif action == "toggle_message":
            message = self.store.get_message(payload["msg_id"])
            if message and message["group_id"] == group_id:
                history.expanded_messages.symmetric_difference_update((message["id"],))
        elif action == "reply":
            message = self.store.get_message(payload["msg_id"])
            if message and message["topic_id"] == history.topic_id:
                self.handle_history_action("history_continue", {"topic_id": message["topic_id"]})
                self.reply_to_msg_id = message["id"]
                self.group_changed(group_id)
            return
        else:
            return
        self.dirty_slots.add("modal")

    def handle_action(self, params):
        action = params["action_id"]
        slot = params.get("slot")
        payload = params.get("payload") or {}
        if action == "close_right_panel" and slot == "right_panel":
            for draft in (self.panel_member_form, self.panel_group_settings):
                if draft:
                    draft.pop("avatar_pick", None)
            self.rpc("ui.set_right_panel", {"open": False})
        elif action == "close_roster" and slot == "popover":
            self.set_surface(False, "card")
        elif action == "refresh_group":
            self.group_changed()
        elif action == "return_canvas" and slot == "modal" and "modal" in self.surfaces:
            self.reset_modal(keep_canvas=True)
        elif action == "view_options" and slot == "header_tools":
            target = self.group_id

            def toggle(ok, result, _error):
                if self.group_id != target:
                    return
                surface = result.get("right_surface") if ok else None
                visible = surface and surface.get("visible")
                if visible and surface.get("plugin_id") == "agent-group":
                    self.set_surface(False, surface["mode"])
                else:
                    self.set_surface(True, "panel" if visible and surface.get("mode") == "panel" else "card")

            self.rpc("app.get_state", {}, toggle)
        elif action == "view_options" and slot in self.surfaces:
            self.dirty_slots.update((slot, "header_tools"))
        elif action == "reorder_topics" and slot == "main_header" and self.group_id:
            self.store.reorder_topics(self.group_id, payload["id"], payload["target_id"], payload["ids"])
            self.dirty_slots.add("main_header")
        elif action == "search_groups":
            self.group_query = payload["value"]
            self.needs_render = True
        elif action == "new_group":
            self.new_group()
        elif action == "select_group":
            group = self.store.get_group(payload["group_id"])
            if group and not group["archived"]:
                self.select_group(group["id"], payload.get("topic_id"))
        elif action == "open_group":
            self.open_group(payload)
        elif action == "open_session":
            self.open_session(payload["session_id"])
        elif slot == "modal" and self.modal_kind == "history":
            if payload.get("group_id", self.group_id) == self.group_id:
                self.handle_history_action(action, payload)
        elif action == "respond_approval":
            self.orchestrator.respond_approval(payload["session_id"], payload["approval_id"], payload.get("option_id"))
        elif action == "answer_question":
            self.orchestrator.answer_question(payload["session_id"], payload["question_id"], payload.get("answers"))
        elif action == "open_member_templates":
            self.modal_template_form = None
            self.open_templates_modal()
            self.group_changed()
        elif action in ("switch_panel_tab", "open_group_settings") and slot == "right_panel":
            self.switch_panel_tab(payload["value"])
            self.group_changed()
        elif action in ("avatar_variant", "avatar_roll", "avatar_restore", "avatar_pick"):
            self.edit_avatar(action, slot, payload, params.get("origin"))
        elif action.startswith("mf_"):
            if slot == "modal" and self.modal_kind == "templates":
                form = self.modal_template_form
            elif slot == "right_panel" and payload.get("group_id", self.group_id) == self.group_id:
                form = self.panel_member_form
            else:
                return
            if form is None:
                return
            if action == "mf_model_picker":
                runner_id = payload["runner_id"]
                if runner_id != form["runner_id"] and not self.runners.get(runner_id, {}).get("available"):
                    raise ValueError("请选择可用的执行器")
                form.update({key: payload[key] for key in MEMBER_SELECTION_FIELDS})
            elif action == f"mf_role_prompt_{self.modal_revision if slot == 'modal' else self.panel_revision}":
                form["role_prompt"] = payload.get("value", "")
                return
            elif action == "mf_is_lead":
                form["is_lead"] = payload["checked"]
            elif action == "mf_permission_mode":
                value = payload["value"]
                if value != "global" and value not in MEMBER_PERMISSION_MODES:
                    raise ValueError("执行权限无效")
                form["permission_mode"] = None if value == "global" else value
            elif action == "mf_allow_multi":
                if payload["checked"]:
                    form["max_concurrency"] = form.get("multi_limit", 3)
                else:
                    if form["max_concurrency"] > 1:
                        form["multi_limit"] = form["max_concurrency"]
                    form["max_concurrency"] = 1
            elif action == "mf_max_concurrency" and payload["value"] in ("2", "3", "4", "5"):
                form["max_concurrency"] = form["multi_limit"] = int(payload["value"])
            elif (
                (slot == "modal" and action == f"mf_text_{self.modal_revision}")
                or (
                    slot == "right_panel"
                    and "right_panel" in self.surfaces
                    and self.panel_tab == "members"
                    and action == f"mf_text_{self.panel_revision}"
                )
            ):
                raw = payload.get("value", "")
                if not isinstance(raw, str):
                    return
                form["display_name"] = raw
                stripped = raw.strip()
                if stripped:
                    scope = "template" if slot == "modal" else "member"
                    avatar = form["avatar"]
                    form["avatar"] = {**avatar, "seed": avatars.seed_for_name(scope, stripped)}
                    form["avatar_seed_custom"] = False
            else:
                return
            self.group_changed()
        elif slot == "modal" and self.modal_kind == "templates" and action in (
            "add_member_template", "edit_member_template", "delete_member_template",
            "cancel_template_form", "save_member_template",
        ):
            if action == "add_member_template":
                self.open_template_form()
            elif action in ("edit_member_template", "delete_member_template"):
                template = self.store.get_member_template(payload["template_id"])
                if template is None:
                    raise ValueError("该模版已删除")
                if action == "edit_member_template":
                    self.open_template_form(template=template)
                else:
                    def delete(_values):
                        self.store.delete_member_template(template["id"])
                        self.clean_avatars()
                        self.group_changed()

                    self.show_dialog({
                        "title": f"删除模版 {template['name']}？", "submit_label": "删除", "fields": [],
                    }, delete)
            elif action == "cancel_template_form":
                self.modal_template_form = None
            elif self.modal_template_form is not None:
                form = self.modal_template_form
                inputs = payload["inputs"]
                changes = {key: form[key] for key in MEMBER_CONFIG_FIELDS}
                template_id = form.get("id")
                current = self.store.get_member_template(template_id) if template_id else None
                runner = self.runners.get(changes["runner_id"], {})
                levels = ui.member_thinking_levels(runner, changes["model"])
                thinking = changes["thinking_level"]
                if levels and not thinking:
                    raise ValueError(ui.MISSING_MAX_THINKING_MESSAGE)
                if not same_member_selection(form, current):
                    if runner.get("available") and thinking and thinking not in levels:
                        raise ValueError("所选模型不支持该思考档位")
                    if ui.is_service_tier_unavailable(runner, changes["model"], changes["service_tier"]):
                        raise ValueError(ui.UNAVAILABLE_SERVICE_TIER_MESSAGE)
                changes.update(name=inputs["mf_display_name"], role_prompt=inputs["mf_role_prompt"])
                avatar = self._avatar_for_save(
                    form["avatar"], form.get("avatar_seed_custom", False),
                    "template", changes["name"], template_id or form.get("new_id") or "",
                )
                if template_id:
                    self.store.update_member_template(template_id, avatar=avatar, **changes)
                else:
                    self.store.create_member_template(avatar=avatar, new_id=form.get("new_id"), **changes)
                self.clean_avatars()
                self.modal_template_form = None
            self.group_changed()
        elif self.group_id and payload.get("group_id", self.group_id) == self.group_id:
            group_id = self.group_id
            topic_id = self.topic_id
            if action in {"select_topic", "rename_topic", "archive_topic"}:
                topic_id = payload.get("topic_id", payload.get("id", topic_id))
                topic = self.store.get_topic(topic_id)
                if not topic or topic["group_id"] != group_id or topic["status"] != "active":
                    return
                if action == "select_topic":
                    self.select_group(group_id, topic_id)
                    return
            elif payload.get("topic_id", topic_id) != topic_id:
                return
            if action in (f"archive_search:{group_id}", "archive_mode", "archive_sender", "archive_clear"):
                if action == "archive_mode":
                    if payload["value"] not in ("topics", "search"):
                        return
                    self.archive.mode = payload["value"]
                elif action == "archive_sender":
                    self.archive.sender = payload["value"]
                    self.archive.mode = "search"
                else:
                    self.archive.query = "" if action == "archive_clear" else payload["value"]
                self.archive.topic_limit = TOPICS_PAGE_SIZE
                self.dirty_slots.update(("right_panel", "modal"))
                return
            elif action in ("archive_back", "archive_earlier", "archive_later"):
                if payload.get("target_topic_id") != self.archive.topic_id:
                    return
                if action == "archive_back":
                    self.archive.topic_id = None
                self.archive.anchor_id = None
                self.archive.before_id = payload["cursor"] if action == "archive_earlier" else None
                self.archive.after_id = payload["cursor"] if action == "archive_later" else None
                self.dirty_slots.update(("right_panel", "modal"))
                return
            elif action == "more_archives":
                self.archive.topic_limit += TOPICS_PAGE_SIZE
                self.dirty_slots.update(("right_panel", "modal"))
                return
            elif action == "toggle_canvas_names" and slot in ("right_panel", "modal"):
                self.canvas_names = not self.canvas_names
                self.dirty_slots.update(("right_panel", "modal"))
                return
            elif action == "roster_page" and slot == "popover":
                self.roster_page = max(0, payload["page"])
                self.dirty_slots.add("popover")
                return
            elif action == "relay_page":
                self.relay_page = max(0, payload["page"])
                self.dirty_slots.add("modal")
                return
            elif action in {"preview_decision", "confirm_decision", "dismiss_decision"}:
                decision_id = payload["decision_id"]
                decision = self.store.get_decision(decision_id)
                if not decision or decision["group_id"] != group_id or decision["topic_id"] != topic_id:
                    return
                self.dirty_slots.add("main_view")
                if decision["status"] != "pending":
                    self.decision_picks.pop(decision_id, None)
                elif action == "dismiss_decision":
                    self.store.cancel_decision(group_id, decision_id)
                    self.decision_picks.pop(decision_id, None)
                elif action == "preview_decision":
                    self.decision_picks[decision_id] = payload["option_id"]
                elif decision_id in self.decision_picks:
                    mcp.resolve_user_decision(
                        self, decision, selected_option_id=self.decision_picks[decision_id], resolved_by="desktop",
                    )
                return
            elif action == "new_topic":
                result = self.orchestrator.start_new_topic(group_id)
                self.select_group(group_id, result["topic_id"])
            elif action == "rename_topic":
                def rename(values):
                    target = self.store.get_topic(topic_id)
                    if not target or target["group_id"] != group_id or target["status"] != "active":
                        return
                    self.store.update_topic(topic_id, title=values["title"])
                    self.sync_session_tags()
                    self.group_changed(group_id)

                self.show_dialog({
                    "title": "重命名话题", "submit_label": "保存",
                    "fields": [{"key": "title", "label": "话题标题", "kind": "text",
                                "required": True, "default": topic["title"]}],
                }, rename)
            elif action == "archive_topic":
                def archive(_values):
                    self.orchestrator.archive_topic(group_id, topic_id)

                if self.orchestrator.topic_activity(group_id, topic_id):
                    self.show_dialog({
                        "title": "停止此话题的任务并归档？", "submit_label": "停止并归档", "fields": [],
                    }, archive)
                else:
                    archive({})
            elif action == "add_member":
                if self.panel_member_form is None:
                    self.open_member_form()
                else:
                    self.switch_panel_tab("members")
                if slot != "right_panel":
                    self.set_surface(True, "panel")
            elif action in ("edit_member", "remove_member", "reset_member", "save_member_as_template"):
                member = self.store.get_member(payload["member_id"])
                if member and member["group_id"] == group_id:
                    if action == "edit_member":
                        self.open_member_form(member)
                    elif action == "save_member_as_template":
                        self.open_template_form(member=member)
                        self.open_templates_modal()
                    elif action == "reset_member":
                        slot_index = payload.get("instance_slot")
                        for execution in self.orchestrator.group_executions(group_id, [member], topic_id=topic_id):
                            index = execution.get("instance_slot")
                            if execution["session_id"] and (slot_index is None or slot_index == index):
                                self.orchestrator.reset_member(member["id"], index, topic_id=topic_id)
                    else:
                        def remove(_values):
                            current = self.store.get_member(member["id"])
                            if not current or any(
                                self.orchestrator.member_state(execution, live=True)["status"] != "idle"
                                for execution in self.orchestrator.group_executions(
                                    group_id, [current], all_topics=True, include_unused=True,
                                )
                            ):
                                raise ValueError("该成员已移除，或仍有会话在运行或等待处理")
                            self.store.remove_member(member["id"])
                            self.clean_avatars()
                            self.orchestrator.member_changed(member["id"], group_id)
                            self.sync_session_tags()
                            self.group_changed(group_id)

                        self.show_dialog({
                            "title": f"移除成员 {member['display_name']}？",
                            "submit_label": "移除", "fields": [],
                        }, remove)
            elif action == "cancel_member_form" and slot == "right_panel":
                self.panel_member_form = None
            elif action == "save_member" and slot == "right_panel" and self.panel_member_form is not None:
                self.save_member(group_id, payload["inputs"])
            elif action == "apply_member_template" and slot == "right_panel" and self.panel_member_form is not None:
                form = self.panel_member_form
                if form.get("id") is not None:
                    return
                template = self.store.get_member_template(payload["template_id"])
                if template is None:
                    raise ValueError("该模版已删除")
                form.update(
                    {key: template[key] for key in MEMBER_CONFIG_FIELDS},
                    display_name=template["name"],
                    avatar=template["avatar"],
                    avatar_seed_custom=self._avatar_seed_is_custom(
                        "template", template["avatar"], template["name"], template["id"],
                    ),
                )
                form.pop("multi_limit", None)
                self.panel_revision += 1
            elif action in ("open_history", "restore_archive"):
                # topic_id 是发起操作的当前话题。检索结果可指向本群的其他话题。
                target_id = payload.get("target_topic_id")
                if target_id:
                    target = self.store.get_topic(target_id)
                    if not target or target["group_id"] != group_id:
                        return
                if action == "restore_archive":
                    if target_id and target["status"] == "archived":
                        self.store.reopen_topic(group_id, target_id)
                        self.select_group(group_id, target_id)
                    return
                anchor = payload.get("msg_id")
                if anchor:
                    target_id = target_id or topic_id
                    message = self.store.get_message(anchor)
                    if not message or message["topic_id"] != target_id:
                        return
                if payload.get("target_topic_id"):
                    self.archive.topic_id = target_id
                    self.archive.anchor_id = anchor
                    self.archive.before_id = self.archive.after_id = None
                    self.dirty_slots.update(("right_panel", "modal"))
                    return
                group = self.store.get_group(group_id)
                self.modal_template_form = None
                self.history = HistoryView(topic_id=target_id, anchor_id=anchor)
                self.history_revision += 1
                self.open_modal("history", f"聊天记录 · {group['name']}", "lg")
                self.dirty_slots.add("modal")
                return
            elif action == "gs_follow_up_mode" and self.panel_tab == "settings":
                if payload["value"] in ("steer", "queue"):
                    self.panel_group_settings["follow_up_mode"] = payload["value"]
            elif (
                slot == "right_panel"
                and "right_panel" in self.surfaces
                and self.panel_tab == "settings"
                and self.panel_group_settings
                and action == f"gs_name_{self.panel_revision}"
            ):
                raw = payload.get("value", "")
                if not isinstance(raw, str):
                    return
                self.panel_group_settings["name"] = raw
                stripped = raw.strip()
                if stripped:
                    avatar = self.panel_group_settings["avatar"]
                    self.panel_group_settings["avatar"] = {
                        **avatar, "seed": avatars.seed_for_name("group", stripped),
                    }
                    self.panel_group_settings["avatar_seed_custom"] = False
            elif action == "notification_settings" and self.panel_tab == "settings":
                self.rpc("app.navigate", {"view": "settings", "plugin_id": "agent-group"})
            elif self.panel_tab == "settings" and action.startswith("gs_") and action.endswith(f"_{self.panel_revision}"):
                field = action[3:].rsplit("_", 1)[0]
                if field in ("context_warn_percent", "watchdog_idle_seconds", "watchdog_tool_seconds"):
                    self.panel_group_settings.setdefault("numbers", {})[field] = payload.get("value", "")
                return
            elif action == "gs_workspace" and self.panel_tab == "settings":
                self.panel_group_settings["workspace_id"] = payload["value"]
            elif action == "save_group_settings" and self.panel_tab == "settings":
                self.save_group_settings(group_id, payload["inputs"])
            elif action == "clear_summary":
                def clear(_values):
                    self.store.clear_topic_summary(topic_id)
                    self.group_changed(group_id)

                self.show_dialog({"title": "清空对话摘要？", "submit_label": "清空", "fields": []}, clear)
            elif action == "archive_group":
                group = self.store.get_group(group_id)

                def archive(_values):
                    self.store.update_group(group_id, archived=True)
                    for topic in self.store.list_topics(group_id, status="active"):
                        self.dirty_unread_sessions.pop(topic["id"], None)
                        self.orchestrator.stop(group_id, topic_id=topic["id"])
                    self.sync_session_tags()
                    if self.group_id == group_id:
                        groups = self.store.list_groups()
                        self.select_group(groups[0]["id"] if groups else None)
                    mcp.register_resources(self)
                    self.toast("群聊已归档", "success")

                self.show_dialog({
                    "title": f"归档群聊「{group['name']}」？", "submit_label": "归档", "fields": [],
                }, archive)
            elif action == "mention_member":
                member = self.store.get_member(payload["member_id"], topic_id=topic_id)
                if not member or member["group_id"] != group_id:
                    return
                name = execution_name(member, payload.get("instance_slot"))
                draft = self.quick_draft if slot == "modal" else self.composer_draft
                separator = " " if draft and not draft[-1].isspace() else ""
                mentioned = f"{draft}{separator}@{name} "
                if slot == "modal":
                    if self.modal_kind == "canvas":
                        self.quick_draft = mentioned
                        self.dirty_slots.add("modal")
                    return
                # 修改声明值即可保留宿主中的图片附件，递增 revision 会清空附件。
                self.composer_draft = self.composer_initial_value = mentioned
                self.dirty_slots.add("main_view")
                return
            elif action == "canvas_send" or action.startswith("canvas_send:"):
                if slot != "modal" or self.modal_kind != "canvas":
                    return
                if action == "canvas_send":
                    if (payload.get("group_id"), payload.get("topic_id")) != (group_id, topic_id):
                        return
                    text = payload["inputs"][ui.QUICK_KEY]
                else:
                    if action != f"canvas_send:{group_id}:{topic_id}":
                        return
                    text = payload.get("value", "")
                    if payload.get("trigger") != "submit":
                        self.quick_draft = text
                        busy = self.orchestrator.draft_targets_busy(
                            self.store.get_group(group_id, topic_id), text,
                            {m["id"]: m for m in self.store.list_members(group_id, topic_id=topic_id)},
                            None, self.member_filter,
                        )
                        if busy != self.quick_busy or not text:
                            self.dirty_slots.add("modal")
                        return
                if not text.strip():
                    return
                self.orchestrator.post_message(
                    group_id, text, delivery_mode=payload.get("delivery_mode"),
                    fallback_target=self.member_filter, topic_id=topic_id,
                )
                self.quick_revision += 1
                self.quick_draft = ""
                self._reset_main_page()
            elif action == "send" or action.startswith("send:"):
                group = self.store.get_group(group_id, topic_id)
                if action.startswith("send:"):
                    if action.split(":") != ["send", group_id, topic_id]:
                        return
                    if payload.get("trigger") != "submit":
                        self.composer_draft = payload.get("value", "")
                        # 清空后再次点击同一成员，宿主也要能识别声明值的变化。
                        if not self.composer_draft and self.composer_initial_value:
                            self.composer_initial_value = ""
                            self.dirty_slots.add("main_view")
                        members = {member["id"]: member for member in self.store.list_members(group_id, topic_id=topic_id)}
                        reference = self.store.get_message(self.reply_to_msg_id) if self.reply_to_msg_id else None
                        busy = self.orchestrator.draft_targets_busy(
                            group, self.composer_draft, members, reference, self.member_filter,
                        )
                        if busy != self.composer_busy:
                            self.composer_busy = busy
                            self.composer_actions_dirty = True
                        return
                inputs = payload.get("inputs") or {}
                content = inputs.get(ui.COMPOSER_KEY, payload.get("value", ""))
                input_images = (payload.get("input_images") or {}).get(ui.COMPOSER_KEY)
                images = [*(payload.get("images") or ()), *(input_images or ())]
                if not content.strip() and not images:
                    return
                self.orchestrator.post_message(
                    group_id, content, reply_to_msg_id=self.reply_to_msg_id, images=images,
                    delivery_mode=payload.get("delivery_mode"), fallback_target=self.member_filter, topic_id=topic_id,
                )
                self.reply_to_msg_id = None
                self.composer_revision += 1
                self.composer_initial_value = ""
                self.composer_draft = ""
                self._reset_main_page()
            elif action == "set_view_mode":
                mode = payload["value"]
                if mode == self.view_mode or mode not in {"all", "main"}:
                    return
                self.view_mode = mode
                self.member_filter = None
                self._reset_main_page()
            elif action == "filter_member":
                member = self.store.get_member(payload["member_id"])
                slot_index = payload.get("instance_slot")
                if not member or member["group_id"] != group_id:
                    return
                if slot_index is not None and (
                    type(slot_index) is not int or not 1 <= slot_index <= member["max_concurrency"]
                    or member["max_concurrency"] == 1
                ):
                    return
                if member["is_lead"] and slot_index is None:
                    self.member_filter = None
                    self.view_mode = "all" if self.view_mode == "main" else "main"
                else:
                    target = (member["id"], slot_index)
                    self.member_filter = None if self.member_filter == target else target
                    self.view_mode = "member" if self.member_filter else "all"
                self._reset_main_page()
            elif action == "toggle_message":
                message_id = payload["msg_id"]
                if message_id in self.displayed:
                    self.expanded_messages.symmetric_difference_update((message_id,))
            elif action == "reply":
                quoted = self.store.get_message(payload["msg_id"])
                if quoted and quoted["topic_id"] == topic_id:
                    self.reply_to_msg_id = quoted["id"]
            elif action == "cancel_reply":
                self.reply_to_msg_id = None
            elif action == "load_earlier":
                if self.current_byte_capped and self.oldest_displayed is not None:
                    self.before_id = self.oldest_displayed
                    self.current_limit = PAGE_SIZE
                else:
                    self.current_limit += PAGE_SIZE
            elif action == "load_latest":
                self._reset_main_page()
            elif action == "stop_group":
                self.orchestrator.stop(group_id, topic_id=topic_id)
            elif action == "stop_member":
                self.orchestrator.stop_member(group_id, payload["member_id"], payload.get("instance_slot"), topic_id=topic_id)
            elif action == "cancel_queued":
                self.orchestrator.cancel_queued(group_id, payload["queued_id"], topic_id=topic_id)
            elif action == "resume_queue":
                self.orchestrator.resume_queue(group_id, payload["session_id"], topic_id=topic_id)
            elif action == "next_control":
                count = len(self.orchestrator.controls_for_topic(group_id, topic_id))
                self.control_index = (self.control_index + 1) % (count or 1)
            self.group_changed()

    def handle_frame(self, frame):
        if self.store:
            self.orchestrator.expire_dispatches(self.clock())
        if "ok" in frame:
            callback = self.callbacks.pop(frame["id"], None)
            if callback:
                callback(frame["ok"], frame.get("result"), frame.get("error") or {})
                for cancel in list(self.orchestrator.removing_members.values()):
                    if cancel:
                        cancel()
            return True

        params = frame.get("params") or {}
        if "method" in frame:
            request_id = frame["id"]
            try:
                if not self.store:
                    raise ValueError("群聊插件正在初始化")
                if frame["method"] == "mcp.call_tool":
                    def reply(value):
                        if value is None:
                            self.emit({"id": request_id, "ok": False, "error": {
                                "code": "execution_failed", "message": "宿主未确认操作成功，请重新查询当前状态",
                            }})
                        else:
                            self.emit({"id": request_id, "ok": True, "result": value})

                    result = mcp.call_tool(self, params, reply)
                elif frame["method"] == "mcp.read_resource":
                    result = mcp.read_resource(self, params)
                else:
                    raise KeyError("不支持该方法")
            except KeyError as error:
                self.emit({"id": request_id, "ok": False,
                           "error": {"code": "not_found", "message": str(error.args[0])}})
            except ValueError as error:
                self.emit({"id": request_id, "ok": False,
                           "error": {"code": "invalid_params", "message": str(error)}})
            else:
                if result is not None:
                    self.emit({"id": request_id, "ok": True, "result": result})
            return True

        event = frame.get("event")
        if event == "host.shutdown":
            if self.store:
                self.store.flush_message_deltas()
            return False
        if event == "host.init":
            self.initialize(params)
        elif self.store:
            if event == "settings.updated":
                self.update_settings(params["settings"])
                self.group_changed()
            elif event == "app.changed":
                self.update_app(params["app"])
            elif event == "ui.slot_state":
                if params["slot"] in ("main_view", "main_header", "header_tools"):
                    slot = params["slot"]
                    self.slot_visibility[slot] = params["visible"]
                    if slot == "main_view":
                        self.set_visible(params["visible"])
                    elif params["visible"]:
                        self.dirty_slots.add(slot)
                elif params["slot"] in ("right_panel", "popover", "modal"):
                    slot = params["slot"]
                    self.slot_visibility[slot] = params["visible"]
                    if slot == "modal":
                        if not params["visible"]:
                            self.reset_modal()
                        elif self.modal_kind is None:
                            self.modal_kind = "canvas"
                            self.surfaces[slot] = "view_options"
                    elif params["visible"]:
                        self.surfaces[slot] = "view_options"
                    else:
                        self.surfaces.pop(slot, None)
                        if slot == "right_panel":
                            for draft in (self.panel_member_form, self.panel_group_settings):
                                if draft:
                                    draft.pop("avatar_pick", None)
                    self.dirty_slots.update(("header_tools", slot))
            elif event == "ui.surface_changed" and params["entry_id"] == "view_options":
                slot = {"card": "popover", "panel": "right_panel", "tab": "modal"}.get(params["mode"])
                if slot and params["visible"]:
                    if slot == "modal" and slot not in self.surfaces:
                        self.reset_modal()
                        self.modal_kind = "canvas"
                    self.surfaces[slot] = "view_options"
                    self.dirty_slots.update(("header_tools", slot))
                elif slot in self.surfaces and not self.slot_visibility.get(slot):
                    # 入口事件按视口投递，槽位可见性按所有挂载端聚合。
                    if slot == "modal":
                        self.reset_modal()
                    else:
                        self.surfaces.pop(slot)
                    self.dirty_slots.add("header_tools")
            elif event == "ui.action":
                try:
                    self.handle_action(params)
                except (KeyError, ValueError) as err:
                    self.toast(str(err), "warning")
            elif event == "core.workspace_changed":
                self.workspaces = {item["id"]: item for item in params["workspaces"]}
                self.group_changed()
            elif event == "core.runners_updated":
                self.runners = {item["id"]: item for item in params["runners"]}
                self.group_changed()
            elif event and event.startswith("core."):
                if event == "core.session_updated":
                    session = params["session"]
                    self.sessions[session["id"]] = session
                elif event == "core.session_deleted":
                    sid = params["session_id"]
                    self.sessions.pop(sid, None)
                    self.forget_session_unread(sid)
                self.orchestrator.handle_event(event, params)
        return True


def main():
    plugin = AgentGroupPlugin()
    inbox = queue.Queue()

    def read_frames():
        for line in sys.stdin:
            inbox.put(line)
        inbox.put(None)

    threading.Thread(target=read_frames, name="群聊 NDJSON 读取", daemon=True).start()
    try:
        while True:
            plugin.poll_watchdog()
            plugin.flush_render()
            try:
                line = inbox.get(timeout=plugin.wait_seconds())
            except queue.Empty:
                continue
            if line is None:
                break
            if not line.strip():
                continue
            try:
                frame = json.loads(line)
            except ValueError:
                plugin.log("warning", "忽略无法解析的 JSON 帧")
                continue
            if not isinstance(frame, dict):
                continue
            try:
                if not plugin.handle_frame(frame):
                    break
            except (KeyError, ValueError, sqlite3.Error) as err:
                plugin.log("error", f"群聊无法处理当前帧（{type(err).__name__}）")
    finally:
        if plugin.store:
            plugin.store.close()


if __name__ == "__main__":
    main()
