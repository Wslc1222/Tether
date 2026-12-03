"""Tether 群聊插件的 NDJSON 入口。"""

import json
import queue
import sqlite3
import sys
import threading
import time

import mcp
import ui
from orchestrator import Orchestrator
from store import OPEN_RUNS, Store, execution_key


PATCH_INTERVAL = 0.120
PAGE_SIZE = 50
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
        self.group_id = None
        self.control_index = 0
        self.reply_to_msg_id = None
        self.composer_revision = 0
        self.before_id = None
        self.oldest_displayed = None
        self.displayed = set()
        self.adjacent_replies = set()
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
        if group_id == self.group_id and message_id in self.displayed:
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

    def select_group(self, group_id):
        if group_id != self.group_id:
            self.group_id = group_id
            self.panel_tab = "members"
            self.panel_member_form = None
            self.panel_group_settings = {}
            self.panel_revision += 1
            self.control_index = 0
            self.reply_to_msg_id = None
            self.before_id = None
            self.composer_revision += 1
        if group_id:
            self.store.mark_read(group_id)
        self.group_changed()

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
        if group:
            members = self.store.list_members(self.group_id)
            page = self.store.list_messages(
                self.group_id, before_id=self.before_id, limit=PAGE_SIZE + 1, latest=True,
            )
            start = len(page)
            remaining = PAGE_CONTENT_BYTES
            for message in reversed(page[-PAGE_SIZE:]):
                size = len(json.dumps(message["content"], ensure_ascii=False).encode("utf-8"))
                if size > remaining and start < len(page):
                    break
                remaining -= size
                start -= 1
            has_earlier = start > 0
            previous = page[start - 1] if has_earlier else None
            messages = page[start:]
            self.oldest_displayed = messages[0]["id"] if messages else None
            self.displayed = {message["id"] for message in messages}
            self.adjacent_replies.clear()
            references = {}
            for message in messages:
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

            executions = self.orchestrator.group_executions(self.group_id, members)
            member_states = {
                execution_key(member["id"], member.get("instance_slot")): self.orchestrator.member_state(member)
                for member in executions
            }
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
                has_earlier=has_earlier, has_later=self.before_id is not None,
                executions=executions, can_start_topic=bool(members) and self.store.topic_has_content(group),
            )
            panel = ui.build_right_panel(
                group, members, workspaces=self.workspaces, runners=self.runners,
                member_states=member_states, tab=self.panel_tab, member_form=self.panel_member_form,
                group_settings=self.panel_group_settings, revision=self.panel_revision,
                token_total=token_total, context_warn_percent=self.settings["context_warn_percent"],
                executions=executions,
            )
        else:
            self.displayed.clear()
            self.adjacent_replies.clear()
            main = ui.build_main_view(None)
            panel = ui.build_right_panel(None)

        sidebar = ui.build_left_sidebar(groups, self.workspaces, self.group_id, active_ids)
        self.send_render("ui.set_badge", badge)
        self.send_render("ui.render", {"slot": "left_sidebar", "root": sidebar})
        self.send_render("ui.render", {"slot": "main_view", "root": main})
        self.send_render("ui.render", {"slot": "right_panel", "root": panel})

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
                member = self.store.get_member(message["sender_id"]) if message["sender_type"] == "member" else None
                reply_id = message["reply_to_msg_id"]
                show_quote = message_id not in self.adjacent_replies
                quoted = self.store.get_message(reply_id) if reply_id and show_quote else None
                execution = self.store.get_execution(member["id"], message["instance_slot"]) if member else None
                state = self.orchestrator.member_state(execution) if execution else None
                card = ui.build_message_card(
                    self.display_message(message), member, quoted, state, show_quote=show_quote,
                )
                self.send_render("ui.render_patch", {"slot": "main_view", "key": card["key"], "node": card})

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
            self.reply_to_msg_id = None
            self.before_id = None
            self.control_index = 0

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
            group = self.store.get_group(self.group_id)
            self.panel_group_settings = {"workspace_id": group["workspace_id"]}
        self.panel_revision += 1

    def open_member_form(self, member=None):
        self.switch_panel_tab("members")
        if member is None:
            runner_id = next((runner["id"] for runner in self.runners.values() if runner["available"]), None)
            self.panel_member_form = {
                "runner_id": runner_id, "model": None, "thinking_level": None,
                "is_lead": False, "can_edit_files": False, "max_concurrency": 1,
            }
        else:
            self.panel_member_form = member.copy()
            if member["max_concurrency"] > 1:
                self.panel_member_form["multi_limit"] = member["max_concurrency"]
        self.panel_revision += 1

    def save_member(self, group_id, inputs):
        form = self.panel_member_form
        if form.get("saving"):
            return
        member_id = form.get("id")
        current = self.store.get_member(member_id) if member_id else None
        if member_id and (not current or current["group_id"] != group_id):
            raise ValueError("该成员已移除，请返回成员列表后重试")

        runner_id = form["runner_id"]
        runner = self.runners.get(runner_id)
        model = form["model"]
        thinking = form["thinking_level"]
        same_runner_model = current and (runner_id, model) == (current["runner_id"], current["model"])
        same_config = same_runner_model and thinking == current["thinking_level"]
        if not same_config:
            if runner is None or not runner["available"]:
                raise ValueError("请选择可用的执行器")
            if thinking and thinking not in ui.member_thinking_levels(runner, model):
                raise ValueError("所选模型不支持该思考档位")

        changes = {
            "display_name": inputs["mf_display_name"],
            "runner_id": runner_id,
            "model": model,
            "thinking_level": thinking,
            "role_prompt": inputs["mf_role_prompt"],
            "is_lead": form["is_lead"],
            "can_edit_files": form["can_edit_files"],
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

        if current and same_runner_model and not same_config and current["session_id"] and changes["max_concurrency"] == 1:
            self.store.validate_member_changes(group_id, member_id, changes)
            form["saving"] = True

            def updated(ok, result, error):
                form.pop("saving")
                if ok:
                    session = self.sessions.get(current["session_id"])
                    if session is not None:
                        session["thinking_level"] = result["thinking_level"]
                    try:
                        saved()
                    except (KeyError, ValueError) as err:
                        self.toast(str(err), "warning")
                else:
                    self.toast(error.get("message", "更新会话思考档位失败"), "warning")
                self.group_changed(group_id)

            self.rpc("core.update_session", {
                "session_id": current["session_id"], "thinking_level": thinking,
            }, updated)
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

                def start(values):
                    self.orchestrator.start_new_topic(group_id, values.get("title", ""))
                    self.reset_topic_view(group_id)
                    self.toast("已开启新话题，成员下次发言将创建新会话", "success")

                self.show_dialog({
                    "title": "开启新话题？（将停止当前回复）" if busy else "开启新话题",
                    "submit_label": "停止并开启" if busy else "开启",
                    "fields": [{"key": "title", "label": "话题标题（选填）", "kind": "text",
                                "required": False, "default": ""}],
                }, start)
            elif action == "switch_panel_tab":
                self.switch_panel_tab(payload["value"])
            elif action == "add_member":
                self.open_member_form()
                if params.get("slot") != "right_panel":
                    self.set_right_panel(True)
            elif action in ("edit_member", "remove_member", "reset_member"):
                member = self.store.get_member(payload["member_id"])
                if member and member["group_id"] == group_id:
                    if action == "edit_member":
                        self.open_member_form(member)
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
            elif action == "cancel_member_form":
                self.panel_member_form = None
            elif action == "save_member" and self.panel_member_form is not None:
                self.save_member(group_id, payload["inputs"])
            elif action.startswith("mf_") and self.panel_member_form is not None:
                form = self.panel_member_form
                if action == "mf_runner":
                    runner = self.runners.get(payload["value"])
                    if runner and runner["available"] and runner["id"] != form["runner_id"]:
                        form.update(runner_id=runner["id"], model=None, thinking_level=None)
                elif action == "mf_model":
                    model = payload["value"]
                    form["model"] = None if model == ui.DEFAULT_OPTION else model
                    runner = self.runners.get(form["runner_id"], {})
                    if form["thinking_level"] not in ui.member_thinking_levels(runner, form["model"]):
                        form["thinking_level"] = None
                elif action == "mf_thinking_level":
                    level = payload["value"]
                    form["thinking_level"] = None if level == ui.DEFAULT_OPTION else level
                elif action in ("mf_is_lead", "mf_can_edit_files"):
                    form[action[3:]] = payload["checked"]
                elif action == "mf_allow_multi":
                    form["max_concurrency"] = (form.get("multi_limit", 3) if payload["checked"] else 1)
                elif action == "mf_max_concurrency" and payload["value"] in ("2", "3", "4", "5"):
                    form["max_concurrency"] = form["multi_limit"] = int(payload["value"])
                else:
                    return
            elif action == "gs_workspace" and self.panel_tab == "settings":
                self.panel_group_settings["workspace_id"] = payload["value"]
            elif action == "save_group_settings" and self.panel_tab == "settings":
                self.save_group_settings(group_id, payload["inputs"])
            elif action == "clear_summary":
                def clear(_values):
                    self.store.clear_group_summary(group_id)
                    self.group_changed(group_id)

                self.show_dialog({"title": "清空群滚动摘要？", "submit_label": "清空", "fields": []}, clear)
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
            elif action == "send":
                inputs = payload.get("inputs", {})
                content = inputs.get(ui.COMPOSER_KEY, payload.get("value", ""))
                if not content.strip():
                    return
                self.orchestrator.post_message(group_id, content, reply_to_msg_id=self.reply_to_msg_id)
                self.reply_to_msg_id = None
                self.composer_revision += 1
                self.before_id = None
            elif action == "reply":
                quoted = self.store.get_message(payload["msg_id"])
                if quoted and quoted["group_id"] == group_id:
                    self.reply_to_msg_id = quoted["id"]
            elif action == "cancel_reply":
                self.reply_to_msg_id = None
            elif action == "load_earlier":
                self.before_id = self.oldest_displayed
            elif action == "load_latest":
                self.before_id = None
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
