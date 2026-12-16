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
        frames = self.frames()
        if frames[0]["event"] == "ui.set_status_items":
            self.footer = frames.pop(0)["params"]["items"]
        frame, = frames
        self.assertEqual(frame["event"], "ui.render")
        return frame["params"]["root"]["children"]

    def reply(self, context):
        self.panel.handle_reply({"id": self.request_id, "ok": True, "result": context})

    def test_initial_query_and_late_reply_do_not_override_newer_focus(self):
        self.panel.handle("app.focus_changed", focus(runners=("beta", "alpha", "beta")))
        root = self.root()
        self.assertEqual([node["children"][0]["children"][0]["value"]
                          for node in root if node["kind"] == "column"], ["beta", "alpha", "other"])
        self.assertEqual(root[2]["children"][0]["children"][1]["label"], "Pro")
        self.assertEqual(root[2]["children"][1]["children"][0]["children"][0]["value_label"], "80%")
        self.assertEqual(root[0]["children"][2]["action_id"], "refresh_accounts")
        self.reply(focus("command"))
        self.assertEqual(root[1]["selected"], "quota")
        self.assertEqual(self.frames(), [])

    def test_member_usage_and_command_footer_follow_different_sessions(self):
        self.reply(focus("member"))
        self.assertEqual(self.root()[2]["value"], "60%")
        self.panel.handle("app.changed", {"app": {"active_session_id": None}})
        self.assertEqual(self.frames(), [{"event": "ui.set_status_items", "params": {"items": []}}])
        self.panel.handle("core.session_updated", {"session": session("member", "alpha", 81)})
        self.assertEqual(self.root()[2]["value"], "81%")
        self.panel.handle("core.session_deleted", {"session_id": "member"})
        self.assertEqual(self.root()[1]["selected"], "quota")
        self.panel.handle("app.focus_changed", focus("command"))
        self.assertEqual(self.root()[2]["value"], "10%")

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
            self.assertEqual(self.root()[2]["value"], "60%")

    def test_hidden_popover_uses_latest_focus_when_reopened(self):
        self.panel.handle("ui.slot_state", {"slot": "popover", "visible": False})
        self.reply(focus("member"))
        self.panel.handle("app.focus_changed", focus(runners=("alpha",)))
        self.assertEqual(self.frames(), [])
        self.panel.handle("ui.slot_state", {"slot": "popover", "visible": True})
        self.assertEqual(self.root()[2]["children"][0]["children"][0]["value"], "alpha")

    def test_empty_session_shortcut_and_close(self):
        self.reply(focus("command"))
        self.root()
        self.panel.handle("core.usage_updated", {"session_id": "command", "usage": {"updated_at_ms": 42}})
        root = self.root()
        self.assertEqual(root[2]["kind"], "empty_state")
        self.assertFalse(any(node["kind"] == "key_value" for node in root))
        self.panel.handle("ui.action", root[-1])
        self.assertEqual(self.root()[1]["selected"], "quota")
        self.panel.handle("ui.action", root[0]["children"][-1])
        self.assertEqual(self.frames(), [{"event": "ui.set_popover", "params": {"open": False}}])

    def test_active_capsule_follows_tabs_and_host_visibility(self):
        self.reply(focus("command"))
        self.root()
        self.panel.handle("core.usage_updated", {"session_id": "command", "usage": {
            "context": {"used_tokens": 42, "window_tokens": 100},
            "last_turn": {"input_tokens": 100, "cached_input_tokens": 88},
            "last_turn_metrics": {"ttft_ms": 1180, "output_tps": 48.2},
        }})
        tabs = self.root()[1]
        self.assertEqual([opt["label"] for opt in tabs["options"]], ["上下文", "缓存", "性能", "额度"])
        self.assertEqual([item["id"] for item in self.footer if item["active"]], ["context"])
        self.panel.handle("ui.action", {"action_id": tabs["action_id"], "payload": {"value": "perf"}})
        root = self.root()
        self.assertEqual([item["id"] for item in self.footer if item["active"]], ["perf"])
        self.assertEqual([card["children"][0]["value"] for card in root[2]["children"]], ["1.18s", "48.2"])
        self.panel.handle("ui.action", self.footer[1])
        self.assertEqual(self.root()[1]["selected"], "cache")
        self.assertEqual([item["id"] for item in self.footer if item["active"]], ["cache"])
        self.panel.handle("ui.slot_state", {"slot": "popover", "visible": False})
        self.assertFalse(any(item["active"] for item in self.frames()[0]["params"]["items"]))

    def test_quota_windows_and_risk_thresholds(self):
        self.reply(focus("command"))
        self.root()
        self.panel.handle("core.account_updated", {"account": {
            "runner_id": "other", "state": "ok", "limits": [
                {"label": "GPT", "window_minutes": 300, "used_percent": 80,
                 "resets_at_ms": usage.time.time() * 1000 + 119000},
                {"label": "GPT", "window_minutes": 10080, "used_percent": 95},
                {"label": "Flash", "used_percent": 8}, {"label": "Pro", "reached": True},
            ],
        }})
        footer, = self.frames()[:1]
        capsule = footer["params"]["items"][-1]
        self.assertEqual(capsule["label"], "额度 20%")
        self.assertIn("other", capsule["tooltip"])
        self.assertIn("5 小时", capsule["tooltip"])
        self.assertIn("2m 后重置", capsule["tooltip"])
        self.panel.handle("ui.action", capsule)
        grid = self.root()[2]["children"][1]
        self.assertTrue(self.footer[-1]["active"])
        self.assertEqual(grid["columns"], 2)
        bars = [card["children"][0] for card in grid["children"]]
        self.assertTrue(all(bar["variant"] == "bar" and "color" not in bar for bar in bars))
        self.assertNotEqual(bars[0]["label"], bars[1]["label"])
        self.assertEqual([bar["tone"] for bar in bars], ["warning", "danger", "info", "danger"])
