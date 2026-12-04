"""Tether 群聊插件的 NDJSON 入口。"""

import json
import queue
import sqlite3
import sys
import threading
import time

import mcp
import ui
from orchestrator import Orchestrator, parse_mentions
from store import (
    MEMBER_CONFIG_FIELDS, MEMBER_PERMISSION_MODES, MEMBER_SELECTION_FIELDS, OPEN_RUNS, Store, execution_key,
    execution_name, same_member_selection,
)


PATCH_INTERVAL = 0.120
PAGE_SIZE = 10
OLD_TOPICS_PAGE_SIZE = 5
# 宿主按 2 MiB 读取 NDJSON 行，为视图节点和 RPC 字段预留空间。
PAGE_CONTENT_BYTES = 2 * 1024 * 1024 - 128 * 1024
DEFAULT_SETTINGS = {
    "context_warn_percent": 70,
    "show_rail_badge": True,
}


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
        self.workspaces = {}
        self.runners = {}
        self.brains = {}
        self.active_workspace_id = None
        self.visible = False
        self.right_panel_visible = False
        self.panel_tab = "members"
        self.panel_member_form = None
        self.panel_group_settings = {}
        self.panel_revision = 0
        self.modal_open = False
        self.modal_template_form = None
        self.modal_revision = 0
        self.group_id = None
        self.control_index = 0
        self.reply_to_msg_id = None
        self.composer_revision = 0
        self.before_id = None
        self.current_limit = PAGE_SIZE
        self.current_byte_capped = False
        self.oldest_displayed = None
        self.old_topics_limit = OLD_TOPICS_PAGE_SIZE
        self.expanded_topics = set()
        self.topic_limits = {}
        self.topic_before_ids = {}
        self.topic_oldest = {}
        self.topic_byte_capped = set()
        self.displayed = set()
        self.adjacent_replies = set()
        self.focused_track = None
        self.track_rail_open = None
        self.track_rail_visible = False
        self.track_latest_msg_ids = {}
        self.needs_render = False
        self.render_requests = 0
        self.patch_ids = set()
        self.next_patch_at = 0.0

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
        self.update_settings(params.get("settings", {}))
        snapshot = params["snapshot"]
        self.sessions = {item["id"]: item for item in snapshot["sessions"]}
        self.workspaces = {item["id"]: item for item in snapshot["workspaces"]}
        self.runners = {item["id"]: item for item in snapshot["runners"]}
        self.orchestrator = Orchestrator(self)
        groups = self.store.list_groups()
        self.group_id = groups[0]["id"] if groups else None
        self.update_app(params.get("app", {}))

        def on_brains(ok, result, _error):
            if ok:
                self.brains = {brain["id"]: brain["display_name"] for brain in result["brains"]}
            mcp.register_tools(self)

        self.rpc("brains.list", {}, on_brains)
        mcp.register_resources(self)
        self.orchestrator.initialize()
        self.sync_session_tags()
        self.group_changed()

    def update_settings(self, values):
        self.settings.update((key, values[key]) for key in DEFAULT_SETTINGS.keys() & values.keys())

    def group_changed(self, group_id=None):
        # 侧栏也反映未读和后台接力状态。
        self.needs_render = True

    def message_changed(self, group_id, message_id):
        if group_id == self.group_id and (
            message_id in self.displayed
            or (self.track_rail_visible and message_id in self.track_latest_msg_ids.values())
        ):
            self.patch_ids.add(message_id)

    def received(self, group_id):
        if group_id != self.group_id or not self.visible:
            self.store.add_unread(group_id)
        self.group_changed(group_id)

    def sync_session_tags(self):
        tags = [{
            "session_id": session_id,
            "item": {
                "id": "agent-group",
                "label": tag["label"],
                "tooltip": f"群聊：{tag['label']}",
                "icon": "messages-square",
                "tone": "info",
                "action_id": "open_group",
                "payload": {"group_id": tag["group_id"]},
            },
        } for session_id, tag in self.store.session_tags().items()]
        self.rpc("ui.set_session_tags", {"tags": tags})

    def update_app(self, state):
        self.active_workspace_id = state.get("active_workspace_id")
        if "active_view" in state:
            self.set_visible(state["active_view"] == "plugin:agent-group")

    def set_visible(self, visible):
        self.visible = visible
        if visible and self.group_id:
            self.store.mark_read(self.group_id)
            self.group_changed()

    def _reset_history_view(self):
        self.before_id = None
        self.current_limit = PAGE_SIZE
        self.current_byte_capped = False
        self.oldest_displayed = None
        self.old_topics_limit = OLD_TOPICS_PAGE_SIZE
        self.expanded_topics.clear()
        self.topic_limits.clear()
        self.topic_before_ids.clear()
        self.topic_oldest.clear()
        self.topic_byte_capped.clear()

    def select_group(self, group_id):
        if group_id != self.group_id:
            self.group_id = group_id
            self.panel_tab = "members"
            self.panel_member_form = None
            self.panel_group_settings = {}
            self.panel_revision += 1
            self.control_index = 0
            self.reply_to_msg_id = None
            self.focused_track = None
            self.track_rail_open = None
            self.track_rail_visible = False
            self.track_latest_msg_ids.clear()
            self._reset_history_view()
            self.composer_revision += 1
        if group_id:
            self.store.mark_read(group_id)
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
        self, group_id, *, after_id=0, before_id=None, limit=PAGE_SIZE,
        remaining_bytes=PAGE_CONTENT_BYTES, allow_empty=False,
    ):
        page = self.store.list_messages(
            group_id, after_id=after_id, before_id=before_id, limit=limit, latest=True,
        )
        messages, byte_capped, remaining_bytes = self._slice_page(
            page, remaining_bytes=remaining_bytes, allow_empty=allow_empty,
        )
        oldest_id = messages[0]["id"] if messages else before_id
        earlier_count = (
            self.store.count_messages(group_id, after_id=after_id, before_id=oldest_id, include_system=False)
            if messages or before_id is not None
            else 0
        )
        return messages, earlier_count, byte_capped, remaining_bytes

    def _slice_track_messages(
        self, group_id, member_id, instance_slot, *, after_id=0, before_id=None,
        limit=PAGE_SIZE, remaining_bytes=PAGE_CONTENT_BYTES,
    ):
        page, earlier_base = self.store.list_track_messages(
            group_id, member_id, instance_slot,
            after_id=after_id, before_id=before_id, limit=limit, latest=True,
        )
        messages, byte_capped, remaining_bytes = self._slice_page(
            page, remaining_bytes=remaining_bytes, allow_empty=False,
        )
        dropped = len(page) - len(messages)
        return messages, earlier_base + dropped, byte_capped, remaining_bytes

    def _build_tracks(self, group_id, executions, member_states, topic_start):
        latest_by_track = self.store.latest_track_messages(group_id, after_id=topic_start)
        tracks = []
        for execution in executions:
            key = execution_key(execution["id"], execution.get("instance_slot"))
            state = member_states.get(key, {"status": "idle"})
            latest = latest_by_track.get(key)
            active = state.get("status") in {"running", "waiting"}
            if not active and latest is None and not execution.get("session_id") and key != self.focused_track:
                continue
            tracks.append({
                "key": key,
                "member": execution,
                "state": state,
                "latest_message": latest,
            })

        def sort_key(item):
            status = item["state"].get("status", "idle")
            latest = item.get("latest_message")
            member = item["member"]
            if status == "waiting":
                tier = 0
            elif status == "running":
                tier = 1
            elif latest is not None:
                tier = 2
            else:
                tier = 3
            latest_id = -(latest["id"]) if latest is not None else 0
            return (tier, latest_id, member.get("sort_order", 0), member.get("instance_slot") or 0)

        tracks.sort(key=sort_key)
        return tracks

    def display_message(self, message):
        session = self.sessions.get(message["session_id"], {})
        return {
            **message,
            "model": session.get("model"),
        }

    def render_views(self):
        groups = self.store.list_groups()
        active_ids = {run["group_id"] for run in self.store.list_runs(statuses=OPEN_RUNS)}
        active_ids.update(turn.group_id for turn in self.orchestrator.turns.values() if not turn.cancelled)
        pending_control = any(self.orchestrator.controls_for_group(group["id"]) for group in groups)
        badge = {"target": "rail", "count": 0, "dot": False}
        if self.settings["show_rail_badge"]:
            badge["count"] = sum(group["unread_count"] for group in groups)
            badge["dot"] = pending_control
        group = self.store.get_group(self.group_id) if self.group_id else None
        members, executions, member_states, token_total = [], [], {}, None
        if group:
            members = self.store.list_members(self.group_id)
            topic_start = group["topic_start_msg_id"]
            executions = self.orchestrator.group_executions(self.group_id, members)
            member_states = {
                execution_key(member["id"], member.get("instance_slot")): self.orchestrator.member_state(member)
                for member in executions
            }
            tracks = self._build_tracks(self.group_id, executions, member_states, topic_start)
            track_by_key = {item["key"]: item for item in tracks}
            if self.focused_track not in track_by_key:
                self.focused_track = None
            show_track_rail = (
                len(tracks) >= 2 if self.track_rail_open is None else (self.track_rail_open and bool(tracks))
            )
            self.track_rail_visible = show_track_rail
            self.track_latest_msg_ids = {
                item["key"]: item["latest_message"]["id"]
                for item in tracks if item.get("latest_message")
            }

            remaining = PAGE_CONTENT_BYTES
            pinned_streaming = []
            if self.focused_track is not None:
                focused_member = track_by_key[self.focused_track]["member"]
                messages, earlier_count, self.current_byte_capped, remaining = self._slice_track_messages(
                    self.group_id, focused_member["id"], focused_member.get("instance_slot"),
                    after_id=topic_start, before_id=self.before_id,
                    limit=self.current_limit, remaining_bytes=remaining,
                )
                self.oldest_displayed = messages[0]["id"] if messages else None
                topic_separator = None
                old_topics = []
                earlier_topics_count = 0
                all_sections = [messages]
            else:
                topic_separator = self.store.get_message(topic_start) if topic_start > 0 else None
                messages, earlier_count, self.current_byte_capped, remaining = self._slice_messages(
                    self.group_id, after_id=topic_start, before_id=self.before_id,
                    limit=self.current_limit, remaining_bytes=remaining,
                )
                self.oldest_displayed = messages[0]["id"] if messages else None
                if self.before_id is None:
                    page_ids = {message["id"] for message in messages}
                    missing_streaming = [
                        message for message in self.store.list_streaming_messages(self.group_id, after_id=topic_start)
                        if message["id"] not in page_ids
                    ]
                    if missing_streaming:
                        pinned_streaming, _, remaining = self._slice_page(
                            missing_streaming, remaining_bytes=remaining, allow_empty=True,
                        )

                raw_old_topics, earlier_topics_count = self.store.list_old_topics(
                    self.group_id, topic_start, limit=self.old_topics_limit,
                )
                visible_topic_ids = {topic["id"] for topic in raw_old_topics}
                self.expanded_topics &= visible_topic_ids
                self.topic_oldest.clear()
                self.topic_byte_capped.clear()
                expanded_slices = {}
                for topic in reversed(raw_old_topics):
                    topic_id = topic["id"]
                    if topic_id not in self.expanded_topics:
                        continue
                    topic_before = self.topic_before_ids.get(topic_id, topic["before_id"])
                    topic_limit = self.topic_limits.get(topic_id, PAGE_SIZE)
                    topic_msgs, topic_earlier, topic_capped, remaining = self._slice_messages(
                        self.group_id, after_id=topic["after_id"], before_id=topic_before,
                        limit=topic_limit, remaining_bytes=remaining, allow_empty=True,
                    )
                    if topic_msgs:
                        self.topic_oldest[topic_id] = topic_msgs[0]["id"]
                    if topic_capped:
                        self.topic_byte_capped.add(topic_id)
                    expanded_slices[topic_id] = (topic_msgs, topic_earlier, topic_capped)

                old_topics = []
                all_sections = []
                for topic in raw_old_topics:
                    topic_id = topic["id"]
                    expanded = topic_id in self.expanded_topics
                    if expanded:
                        topic_msgs, topic_earlier, topic_capped = expanded_slices[topic_id]
                        all_sections.append(topic_msgs)
                        old_topics.append({
                            **topic,
                            "expanded": True,
                            "messages": [self.display_message(message) for message in topic_msgs],
                            "earlier_count": topic_earlier,
                            "has_later": topic_id in self.topic_before_ids,
                            "byte_capped": topic_capped,
                        })
                    else:
                        old_topics.append({**topic, "expanded": False})
                all_sections.append(messages)

            self.displayed = {message["id"] for section in all_sections for message in section}
            self.displayed.update(message["id"] for message in pinned_streaming)
            self.adjacent_replies.clear()
            references = {}
            for section in all_sections:
                previous = None
                for message in section:
                    reply_id = message["reply_to_msg_id"]
                    same_day = (
                        previous is not None
                        and ui.datetime.fromtimestamp(previous["created_at_ms"] / 1000).date()
                        == ui.datetime.fromtimestamp(message["created_at_ms"] / 1000).date()
                    )
                    if reply_id and previous is not None and reply_id == previous["id"] and same_day:
                        self.adjacent_replies.add(message["id"])
                    elif reply_id and reply_id not in self.displayed and reply_id not in references:
                        references[reply_id] = self.store.get_message(reply_id)
                    previous = message
            for message in pinned_streaming:
                reply_id = message["reply_to_msg_id"]
                if reply_id and reply_id not in self.displayed and reply_id not in references:
                    references[reply_id] = self.store.get_message(reply_id)

            controls = self.orchestrator.controls_for_group(self.group_id)
            self.control_index %= len(controls) or 1
            token_total = self.orchestrator.group_token_total(self.group_id)
            main = ui.build_main_view(
                group, members, [self.display_message(message) for message in messages],
                workspace_name=self.workspaces.get(group["workspace_id"], {}).get("name", ""),
                member_states=member_states,
                controls=controls, active_control_index=self.control_index,
                composer_revision=self.composer_revision,
                reply_to=self.store.get_message(self.reply_to_msg_id) if self.reply_to_msg_id else None,
                active=self.group_id in active_ids,
                referenced_messages=references, adjacent_replies=self.adjacent_replies,
                earlier_count=earlier_count, has_later=self.before_id is not None,
                executions=executions, can_start_topic=bool(members) and self.store.topic_has_content(group),
                old_topics=old_topics, earlier_topics_count=earlier_topics_count,
                topic_separator=topic_separator,
                tracks=tracks, show_track_rail=show_track_rail, focused_track=self.focused_track,
                pinned_streaming=[self.display_message(message) for message in pinned_streaming],
            )
        else:
            self.displayed.clear()
            self.adjacent_replies.clear()
            self.focused_track = None
            self.track_rail_visible = False
            self.track_latest_msg_ids.clear()
            main = ui.build_main_view(None)

        templates = self.store.list_member_templates()
        panel = ui.build_right_panel(
            group, members, workspaces=self.workspaces, runners=self.runners,
            member_states=member_states, tab=self.panel_tab, member_form=self.panel_member_form,
            group_settings=self.panel_group_settings, revision=self.panel_revision,
            token_total=token_total, context_warn_percent=self.settings["context_warn_percent"],
            executions=executions, templates=templates,
        )

        sidebar = ui.build_left_sidebar(groups, self.workspaces, self.group_id, active_ids, len(templates))
        self.send_render("ui.set_badge", badge)
        self.send_render("ui.render", {"slot": "left_sidebar", "root": sidebar})
        self.send_render("ui.render", {"slot": "main_view", "root": main})
        self.send_render("ui.render", {"slot": "right_panel", "root": panel})
        if self.modal_open:
            modal = ui.build_templates_modal(templates, self.runners, self.modal_template_form, self.modal_revision)
            self.send_render("ui.render", {"slot": "modal", "root": modal})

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
        if self.render_requests:
            return
        if self.needs_render:
            self.needs_render = False
            self.patch_ids.clear()
            self.render_views()
        elif self.patch_ids and self.clock() >= self.next_patch_at:
            self.next_patch_at = self.clock() + PATCH_INTERVAL
            patches, self.patch_ids = self.patch_ids, set()
            for message_id in sorted(patches):
                message = self.store.get_message(message_id)
                if message is None:
                    continue
                member = self.store.get_member(message["sender_id"]) if message["sender_type"] == "member" else None
                execution = self.store.get_execution(member["id"], message["instance_slot"]) if member else None
                state = self.orchestrator.member_state(execution) if execution else None
                if message_id in self.displayed:
                    reply_id = message["reply_to_msg_id"]
                    show_quote = message_id not in self.adjacent_replies
                    quoted = self.store.get_message(reply_id) if reply_id and show_quote else None
                    card = ui.build_message_card(
                        self.display_message(message), member, quoted, state, show_quote=show_quote,
                    )
                    self.send_render("ui.render_patch", {"slot": "main_view", "key": card["key"], "node": card})
                if self.track_rail_visible and member is not None:
                    track_key = execution_key(member["id"], message["instance_slot"])
                    if self.track_latest_msg_ids.get(track_key) == message_id:
                        preview = ui.build_track_preview(track_key, message, state)
                        self.send_render("ui.render_patch", {"slot": "main_view", "key": preview["key"], "node": preview})

    def wait_seconds(self):
        if not self.render_requests and self.patch_ids:
            return max(0.0, self.next_patch_at - self.clock())
        return None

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

    def reset_topic_view(self, group_id):
        if self.group_id == group_id:
            self.composer_revision += 1
            self.reply_to_msg_id = None
            self.control_index = 0
            self.focused_track = None
            self.track_rail_open = None
            self._reset_history_view()

    def new_group(self):
        if not self.workspaces:
            self.toast("请先在 Tether 添加工作区", "warning")
            return

        def create(values):
            workspace_id = values["workspace_id"]
            if workspace_id not in self.workspaces:
                raise ValueError("请选择可用的工作区")
            group = self.store.create_group(values["name"], workspace_id, values.get("description", ""))
            self.select_group(group["id"])
            mcp.register_resources(self)
            self.set_right_panel(True)

        self.show_dialog(
            ui.group_dialog(self.workspaces, self.active_workspace_id),
            create,
        )

    def set_right_panel(self, open_panel):
        def updated(ok, _result, error):
            if not ok:
                self.toast(error.get("message", "无法切换群聊面板"), "warning")

        self.rpc("ui.set_right_panel", {"open": open_panel}, updated)

    def switch_panel_tab(self, tab):
        if tab not in ("members", "settings") or tab == self.panel_tab:
            return
        self.panel_tab = tab
        self.panel_member_form = None
        self.panel_group_settings = {}
        if tab == "settings":
            group = self.store.get_group(self.group_id) if self.group_id else None
            if group:
                self.panel_group_settings = {"workspace_id": group["workspace_id"]}
        self.panel_revision += 1

    def blank_member_form(self):
        available = [runner for runner in self.runners.values() if runner["available"]]
        runner = next((item for item in available if item.get("detected_models")), available[0] if available else {})
        models = runner.get("detected_models", ())
        model = runner.get("default_model")
        if models and model not in models:
            model = models[0]
        return {
            "runner_id": runner.get("id"), "model": model,
            "thinking_level": ui.member_max_thinking_level(runner, model, None),
            "service_tier": None, "role_prompt": "",
            "is_lead": False, "permission_mode": None, "max_concurrency": 1,
        }

    def open_member_form(self, member=None):
        self.switch_panel_tab("members")
        self.panel_member_form = member.copy() if member is not None else self.blank_member_form()
        self.panel_revision += 1

    def open_templates_modal(self):
        self.modal_open = True

        def opened(ok, _result, error):
            if not ok:
                self.modal_open = False
                self.modal_template_form = None
                self.toast(error.get("message", "无法打开成员模版"), "warning")

        self.rpc("ui.set_modal", {"open": True, "title": "成员模版", "size": "md"}, opened)

    def open_template_form(self, *, template=None, member=None):
        if template is not None:
            self.modal_template_form = {**template, "display_name": template["name"]}
        elif member is not None:
            self.modal_template_form = {key: member[key] for key in MEMBER_CONFIG_FIELDS}
            self.modal_template_form["display_name"] = member["display_name"]
        else:
            self.modal_template_form = self.blank_member_form()
        self.modal_revision += 1

    def save_member(self, group_id, inputs):
        form = self.panel_member_form
        if form.get("saving"):
            return
        member_id = form.get("id")
        current = self.store.get_member(member_id) if member_id else None
        if member_id and (not current or current["group_id"] != group_id):
            raise ValueError("该成员已移除，请返回成员列表后重试")

        runner_id = form["runner_id"]
        runner = self.runners.get(runner_id, {})
        model = form["model"]
        thinking = form["thinking_level"]
        levels = ui.member_thinking_levels(runner, model)
        service_tier = form["service_tier"]
        same_runner_model = current and (runner_id, model) == (current["runner_id"], current["model"])
        same_config = same_member_selection(form, current)
        if not same_config:
            if not runner.get("available"):
                raise ValueError("请选择可用的执行器")
            if not same_runner_model and ui.is_model_unavailable(runner, model):
                raise ValueError(ui.UNAVAILABLE_MODEL_MESSAGE)
            if thinking and thinking not in levels:
                raise ValueError("所选模型不支持该思考档位")
            if ui.is_service_tier_unavailable(runner, model, service_tier):
                raise ValueError(ui.UNAVAILABLE_SERVICE_TIER_MESSAGE)
        if levels and not thinking:
            raise ValueError(ui.MISSING_MAX_THINKING_MESSAGE)

        changes = {
            "display_name": inputs["mf_display_name"],
            "runner_id": runner_id,
            "model": model,
            "thinking_level": thinking,
            "service_tier": service_tier,
            "role_prompt": inputs["mf_role_prompt"],
            "is_lead": form["is_lead"],
            "permission_mode": form["permission_mode"],
            "max_concurrency": form["max_concurrency"],
        }
        if current:
            changed = {key for key, value in changes.items() if value != current[key]}
            maximum = changes["max_concurrency"]
            instances_kept = changed <= {"max_concurrency"} and min(maximum, current["max_concurrency"]) > 1
            busy = [
                execution for execution in self.orchestrator.group_executions(group_id, [current])
                if (not instances_kept or execution["instance_slot"] > maximum)
                and self.orchestrator.member_state(execution)["status"] != "idle"
            ]
            if busy:
                raise ValueError("该成员有受影响的实例正在运行或等待处理，请先停止对应实例")

        def saved():
            if current:
                self.store.update_member(member_id, **changes)
                self.orchestrator.member_changed(member_id, group_id)
            else:
                self.store.add_member(group_id, **changes)
            if self.panel_member_form is form:
                self.panel_member_form = None
            self.sync_session_tags()

        session_options = {key: changes[key] for key in ("thinking_level", "service_tier", "permission_mode")}
        options_changed = current and any(value != current[key] for key, value in session_options.items())
        if (current and same_runner_model and current["session_id"] and changes["max_concurrency"] == 1
                and options_changed):
            if thinking != current["thinking_level"]:
                delegated = ui.clamp_thinking_level(current["delegated_thinking_level"], thinking, levels)
                changes["delegated_thinking_level"] = delegated if delegated != thinking else None
                session_options["thinking_level"] = delegated or thinking
            else:
                session_options.pop("thinking_level")
            self.store.validate_member_changes(group_id, member_id, changes)
            form["saving"] = True

            def updated(ok, result, error):
                form.pop("saving")
                if ok:
                    session = self.sessions.get(current["session_id"])
                    if session is not None:
                        session.update({key: result.get(key) for key in session_options})
                    try:
                        saved()
                    except (KeyError, ValueError) as err:
                        self.toast(str(err), "warning")
                else:
                    self.toast(error.get("message", "更新会话档位失败"), "warning")
                self.group_changed(group_id)

            self.rpc("core.update_session", {"session_id": current["session_id"], **session_options}, updated)
        else:
            if current and not same_runner_model:
                changes.update(session_id=None, last_seen_msg_id=self.store.get_group(group_id)["topic_start_msg_id"],
                               prompt_seeded=False)
            saved()

    def save_group_settings(self, group_id, inputs):
        settings = self.panel_group_settings
        group = self.store.get_group(group_id)
        workspace_id = settings["workspace_id"]
        if workspace_id != group["workspace_id"]:
            if workspace_id not in self.workspaces:
                raise ValueError("请选择可用的工作区")
            if self.store.group_session_ids(group_id):
                raise ValueError("已创建成员会话的群聊无法更换工作区")
        self.store.update_group(
            group_id, name=inputs["gs_name"], workspace_id=workspace_id,
            description=inputs["gs_desc"],
        )
        self.sync_session_tags()
        mcp.register_resources(self)
        self.toast("群设置已保存", "success")

    def open_session(self, session_id):
        if not session_id or session_id not in self.sessions:
            self.toast("原会话已不可用", "warning")
            return

        def opened(ok, _result, error):
            if not ok:
                self.toast(error.get("message", "无法打开原会话"), "warning")

        self.rpc("app.navigate", {"view": "command", "session_id": session_id}, opened)

    def handle_action(self, params):
        action = params["action_id"]
        slot = params.get("slot")
        payload = params.get("payload") or {}
        if action == "new_group":
            self.new_group()
        elif action in ("select_group", "open_group"):
            group = self.store.get_group(payload["group_id"])
            if group and not group["archived"]:
                self.select_group(group["id"])
                if action == "open_group":
                    self.rpc("app.navigate", {"view": "plugin:agent-group"})
        elif action == "open_session":
            self.open_session(payload["session_id"])
        elif action == "respond_approval":
            self.orchestrator.respond_approval(payload["session_id"], payload["approval_id"], payload.get("option_id"))
        elif action == "answer_question":
            self.orchestrator.answer_question(payload["session_id"], payload["question_id"], payload.get("answers"))
        elif action == "open_member_templates":
            self.modal_template_form = None
            self.open_templates_modal()
            self.group_changed()
        elif action == "switch_panel_tab" and slot == "right_panel":
            self.switch_panel_tab(payload["value"])
            self.group_changed()
        elif action.startswith("mf_"):
            if slot == "modal" and self.modal_open:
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
            else:
                return
            self.group_changed()
        elif slot == "modal" and self.modal_open and action in (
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
                if template_id:
                    self.store.update_member_template(template_id, **changes)
                else:
                    self.store.create_member_template(**changes)
                self.modal_template_form = None
            self.group_changed()
        elif self.group_id and payload.get("group_id", self.group_id) == self.group_id:
            group_id = self.group_id
            if action == "toggle_right_panel":
                self.set_right_panel(not self.right_panel_visible)
            elif action == "new_topic":
                group = self.store.get_group(group_id)
                if not group or group["archived"] or not self.store.list_members(group_id):
                    return
                if not self.store.topic_has_content(group):
                    return
                busy = bool(self.store.list_runs(group_id, OPEN_RUNS)) or any(
                    self.orchestrator.member_state(member)["status"] != "idle"
                    for member in self.orchestrator.group_executions(group_id)
                )

                def start(_values):
                    self.orchestrator.start_new_topic(group_id)
                    self.reset_topic_view(group_id)
                    self.toast("已开启新话题", "success")

                self.show_dialog({
                    "title": "开启新话题？（将停止当前回复）" if busy else "开启新话题？",
                    "submit_label": "停止并开启" if busy else "开启",
                    "fields": [],
                }, start)
            elif action == "add_member":
                self.open_member_form()
                if params.get("slot") != "right_panel":
                    self.set_right_panel(True)
            elif action in ("edit_member", "remove_member", "reset_member", "save_member_as_template"):
                member = self.store.get_member(payload["member_id"])
                if member and member["group_id"] == group_id:
                    if action == "edit_member":
                        self.open_member_form(member)
                    elif action == "save_member_as_template":
                        self.open_template_form(member=member)
                        self.open_templates_modal()
                    elif action == "reset_member":
                        self.orchestrator.reset_member(member["id"], payload.get("instance_slot"))
                    else:
                        def remove(_values):
                            current = self.store.get_member(member["id"])
                            if not current or any(
                                self.orchestrator.member_state(execution)["status"] != "idle"
                                for execution in self.orchestrator.group_executions(group_id, [current])
                            ):
                                raise ValueError("该成员已移除，或仍有会话在运行或等待处理")
                            self.store.remove_member(member["id"])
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
                form.update({key: template[key] for key in MEMBER_CONFIG_FIELDS}, display_name=template["name"])
                form.pop("multi_limit", None)
                self.panel_revision += 1
            elif action == "gs_workspace" and self.panel_tab == "settings":
                self.panel_group_settings["workspace_id"] = payload["value"]
            elif action == "save_group_settings" and self.panel_tab == "settings":
                self.save_group_settings(group_id, payload["inputs"])
            elif action == "clear_summary":
                def clear(_values):
                    self.store.clear_group_summary(group_id)
                    self.group_changed(group_id)

                self.show_dialog({"title": "清空对话摘要？", "submit_label": "清空", "fields": []}, clear)
            elif action == "archive_group":
                group = self.store.get_group(group_id)

                def archive(_values):
                    self.store.update_group(group_id, archived=True)
                    self.orchestrator.stop(group_id)
                    self.sync_session_tags()
                    if self.group_id == group_id:
                        groups = self.store.list_groups()
                        self.select_group(groups[0]["id"] if groups else None)
                    mcp.register_resources(self)
                    self.toast("群聊已归档", "success")

                self.show_dialog({
                    "title": f"归档群聊「{group['name']}」？", "submit_label": "归档", "fields": [],
                }, archive)
            elif action == "send" or action.startswith("send:"):
                group = self.store.get_group(group_id)
                topic_start = group["topic_start_msg_id"]
                if action.startswith("send:"):
                    if action.split(":") != ["send", group_id, str(topic_start)]:
                        return
                elif payload.get("topic_start_msg_id", topic_start) != topic_start:
                    return
                inputs = payload.get("inputs") or {}
                content = inputs.get(ui.COMPOSER_KEY, payload.get("value", ""))
                input_images = (payload.get("input_images") or {}).get(ui.COMPOSER_KEY)
                images = [*(payload.get("images") or ()), *(input_images or ())]
                if not content.strip() and not images:
                    return
                if self.focused_track and self.reply_to_msg_id is None:
                    members = self.store.list_members(group_id)
                    executions = self.orchestrator.group_executions(group_id, members)
                    focused = next(
                        (item for item in executions
                         if execution_key(item["id"], item.get("instance_slot")) == self.focused_track),
                        None,
                    )
                    if focused is not None:
                        names = [item["display_name"] for item in members]
                        for item in members:
                            if item["max_concurrency"] > 1:
                                names.extend(
                                    execution_name(item, slot)
                                    for slot in range(1, item["max_concurrency"] + 1)
                                )
                        if not parse_mentions(content, names, "user"):
                            target_name = execution_name(focused, focused.get("instance_slot"))
                            content = f"@{target_name} {content}" if content.strip() else f"@{target_name}"
                self.orchestrator.post_message(group_id, content, reply_to_msg_id=self.reply_to_msg_id, images=images)
                self.reply_to_msg_id = None
                self.composer_revision += 1
                if self.before_id is not None:
                    self.before_id = None
                    self.current_limit = PAGE_SIZE
            elif action == "toggle_track_rail":
                self.track_rail_open = not self.track_rail_visible
            elif action == "focus_track":
                target = payload.get("track_key")
                self.focused_track = None if target is None or target == self.focused_track else target
                self.before_id = None
                self.current_limit = PAGE_SIZE
            elif action == "reply":
                quoted = self.store.get_message(payload["msg_id"])
                if quoted and quoted["group_id"] == group_id:
                    self.reply_to_msg_id = quoted["id"]
            elif action == "cancel_reply":
                self.reply_to_msg_id = None
            elif action == "toggle_topic":
                topic_id = payload.get("topic_id")
                if isinstance(topic_id, int):
                    if topic_id in self.expanded_topics:
                        self.expanded_topics.remove(topic_id)
                        self.topic_limits.pop(topic_id, None)
                        self.topic_before_ids.pop(topic_id, None)
                        self.topic_oldest.pop(topic_id, None)
                        self.topic_byte_capped.discard(topic_id)
                    else:
                        self.expanded_topics.add(topic_id)
                        self.topic_limits.setdefault(topic_id, PAGE_SIZE)
            elif action == "load_earlier_topics":
                self.old_topics_limit += OLD_TOPICS_PAGE_SIZE
            elif action == "load_earlier":
                topic_id = payload.get("topic_id")
                if isinstance(topic_id, int):
                    if topic_id in self.topic_byte_capped and topic_id in self.topic_oldest:
                        self.topic_before_ids[topic_id] = self.topic_oldest[topic_id]
                        self.topic_limits[topic_id] = PAGE_SIZE
                    else:
                        self.topic_limits[topic_id] = self.topic_limits.get(topic_id, PAGE_SIZE) + PAGE_SIZE
                elif self.current_byte_capped and self.oldest_displayed is not None:
                    self.before_id = self.oldest_displayed
                    self.current_limit = PAGE_SIZE
                else:
                    self.current_limit += PAGE_SIZE
            elif action == "load_latest":
                topic_id = payload.get("topic_id")
                if isinstance(topic_id, int):
                    self.topic_before_ids.pop(topic_id, None)
                    self.topic_limits[topic_id] = PAGE_SIZE
                else:
                    self.before_id = None
                    self.current_limit = PAGE_SIZE
            elif action == "stop_group":
                active_sessions = [
                    member["session_id"] for member in self.orchestrator.group_executions(group_id)
                    if member["session_id"]
                    and execution_key(member["id"], member.get("instance_slot")) not in self.orchestrator.turns
                    and self.orchestrator.member_state(member)["status"] != "idle"
                ]
                self.orchestrator.stop(group_id)
                for session_id in active_sessions:
                    self.rpc("core.cancel_session", {"session_id": session_id})
            elif action == "stop_member":
                self.orchestrator.stop_member(group_id, payload["member_id"], payload.get("instance_slot"))
            elif action == "next_control":
                count = len(self.orchestrator.controls_for_group(group_id))
                self.control_index = (self.control_index + 1) % (count or 1)
            self.group_changed()

    def handle_frame(self, frame):
        if "ok" in frame:
            callback = self.callbacks.pop(frame["id"], None)
            if callback:
                callback(frame["ok"], frame.get("result"), frame.get("error") or {})
            return True

        params = frame.get("params") or {}
        if "method" in frame:
            request_id = frame["id"]
            try:
                if not self.store:
                    raise ValueError("群聊插件正在初始化")
                if frame["method"] == "mcp.call_tool":
                    result = mcp.call_tool(self, params)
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
                self.emit({"id": request_id, "ok": True, "result": result})
            return True

        event = frame.get("event")
        if event == "host.shutdown":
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
                if params["slot"] == "main_view":
                    self.set_visible(params["visible"])
                elif params["slot"] == "right_panel":
                    self.right_panel_visible = params["visible"]
                elif params["slot"] == "modal" and not params["visible"]:
                    self.modal_open = False
                    self.modal_template_form = None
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
                    self.sessions.pop(params["session_id"], None)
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
