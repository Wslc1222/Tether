"""用量面板的初始焦点、群聊额度和单会话联动。"""

from __future__ import annotations

import io
import json
import unittest
from contextlib import redirect_stdout
from importlib.util import module_from_spec, spec_from_file_location
from pathlib import Path


spec = spec_from_file_location("usage_panel", Path(__file__).resolve().parents[1] / "main.py")
usage = module_from_spec(spec)
spec.loader.exec_module(usage)


def focus(session=None, runners=("beta", "alpha")):
    return {"view": "plugin:agent-group", "workspace_id": "group",
            "session_id": session, "runner_ids": list(runners)}


def session(sid, runner, used):
    return {"id": sid, "runner_id": runner,
            "usage": {"context": {"used_tokens": used, "window_tokens": 100}}}


class UsagePanelTests(unittest.TestCase):
    def setUp(self):
        self.panel = usage.UsagePanel()
        self.output = io.StringIO()
        redirect = redirect_stdout(self.output)
        redirect.__enter__()
        self.addCleanup(redirect.__exit__, None, None, None)
        self.panel.handle("host.init", {
            "protocol_version": 3,
            "app": {"active_view": "plugin:agent-group", "active_session_id": "command"},
            "settings": {},
            "snapshot": {
                "sessions": [session("command", "other", 10), session("member", "alpha", 60)],
                "runners": [{"id": runner, "available": runner != "other"}
                            for runner in ("other", "alpha", "beta")],
                "accounts": [{"runner_id": "beta", "state": "ok", "plan": {"label": "Pro"},
                              "limits": [{"label": "每周", "used_percent": 20}]}],
            },
        })
        request, footer = self.frames()
        self.assertEqual((request["method"], request["params"]), ("app.get_focus_context", {}))
        self.request_id = request["id"]
        self.assertEqual(footer["params"]["items"][0]["label"], "上下文 10%")
        self.panel.handle("ui.slot_state", {"slot": "popover", "visible": True})
        self.assertEqual(self.frames(), [])

    def frames(self):
        rows = self.output.getvalue().splitlines()
        self.output.seek(0)
        self.output.truncate()
        return [json.loads(line) for line in rows]

    def root(self):
        frame, = self.frames()
        self.assertEqual(frame["event"], "ui.render")
        return frame["params"]["root"]["children"]

    def reply(self, context):
        self.panel.handle_reply({"id": self.request_id, "ok": True, "result": context})

    def test_initial_query_and_late_reply_do_not_override_newer_focus(self):
        self.panel.handle("app.focus_changed", focus(runners=("beta", "alpha", "beta")))
        root = self.root()
        self.assertEqual([node["children"][0]["children"][0]["value"]
                          for node in root if node["kind"] == "column"], ["beta", "alpha", "other"])
        self.assertEqual(root[1]["children"][0]["children"][1]["label"], "Pro")
        self.assertEqual(root[1]["children"][1]["children"][0]["value_label"], "80%")
        self.assertEqual(root[0]["children"][2]["children"][0]["action_id"], "refresh_accounts")
        self.reply(focus("command"))
        self.panel.handle("ui.action", {"action_id": "page_next"})
        self.assertEqual(self.frames(), [])

    def test_member_usage_and_command_footer_follow_different_sessions(self):
        self.reply(focus("member"))
        self.assertEqual(self.root()[1]["value_label"], "60 / 100 (60%)")
        self.panel.handle("app.changed", {"app": {"active_session_id": None}})
        self.assertEqual(self.frames(), [{"event": "ui.set_status_items", "params": {"items": []}}])
        self.panel.handle("core.session_updated", {"session": session("member", "alpha", 81)})
        self.assertEqual(self.root()[1]["value_label"], "81 / 100 (81%)")
        self.panel.handle("core.session_deleted", {"session_id": "member"})
        self.assertEqual(self.root()[0]["children"][1]["children"][0]["value"], "额度")
        self.panel.handle("app.focus_changed", focus("command"))
        self.assertEqual(self.root()[1]["value_label"], "10 / 100 (10%)")

    def test_refresh_in_progress_does_not_force_quota_after_switch(self):
        self.reply(focus())
        self.root()
        self.panel.handle("ui.action", {"action_id": "refresh_accounts"})
        requests = [f for f in self.frames() if f.get("method") == "core.refresh_account"]
        self.assertEqual([f["params"]["runner_id"] for f in requests], ["alpha", "beta"])
        self.panel.handle("ui.action", {"action_id": "refresh_accounts"})
        self.assertFalse(any("method" in f for f in self.frames()))
        self.panel.handle("app.focus_changed", focus("member"))
        self.root()
        for request in requests:
            self.panel.handle_reply({"id": request["id"], "ok": True, "result": {}})
            self.assertEqual(self.root()[1]["value_label"], "60 / 100 (60%)")

    def test_hidden_popover_uses_latest_focus_when_reopened(self):
        self.panel.handle("ui.slot_state", {"slot": "popover", "visible": False})
        self.reply(focus("member"))
        self.panel.handle("app.focus_changed", focus(runners=("alpha",)))
        self.assertEqual(self.frames(), [])
        self.panel.handle("ui.slot_state", {"slot": "popover", "visible": True})
        self.assertEqual(self.root()[1]["children"][0]["children"][0]["value"], "alpha")
