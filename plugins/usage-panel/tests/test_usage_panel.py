"""用量面板的初始焦点、群聊额度和单会话联动。"""

from __future__ import annotations

import io
import json
import sqlite3
import unittest
from contextlib import redirect_stdout
from importlib.util import module_from_spec, spec_from_file_location
from pathlib import Path
from tempfile import TemporaryDirectory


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
        self.addCleanup(lambda: self.panel.ledger.db.close())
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
        for frame in frames:
            if frame.get("event") == "ui.set_status_items":
                self.footer = frame["params"]["items"]
        frame, = [f for f in frames if f.get("event") == "ui.render" and f["params"]["slot"] == "popover"]
        self.assertEqual(frame["event"], "ui.render")
        return frame["params"]["root"]["children"]

    def reply(self, context):
        self.panel.handle_reply({"id": self.request_id, "ok": True, "result": context})

    def test_initial_query_and_late_reply_do_not_override_newer_focus(self):
        self.panel.handle("app.focus_changed", focus(runners=("beta", "alpha", "beta")))
        root = self.root()
        cards = [node for node in root if node.get("key", "").startswith("quota-card-")]
        self.assertEqual(len(cards), 1)
        head = cards[0]["children"][0]["children"]
        self.assertEqual((head[0]["name"], head[1]["value"], head[2]["label"]), ("runner:beta", "beta", "Pro"))
        self.assertEqual(cards[0]["children"][1]["items"][0]["value_label"], "80%")
        self.assertEqual(root[0]["children"][-2]["action_id"], "refresh_accounts")
        self.assertEqual(root[-2]["payload"]["runner"], "alpha")
        self.assertNotIn("runner:other", str(root))
        self.reply(focus("command"))
        self.assertEqual(root[2]["selected"], "quota")
        self.assertEqual(self.frames(), [])

    def walk(self, node):
        yield node
        for child in node.get("children", []):
            yield from self.walk(child)

    def test_member_usage_and_command_footer_follow_different_sessions(self):
        self.reply(focus("member"))
        self.root()
        self.panel.handle("ui.action", {"action_id": "set_page", "payload": {"value": "context"}})
        stats = [n for n in self.walk({"kind": "root", "children": self.root()}) if n["kind"] == "stat"]
        self.assertEqual(stats[0]["value"], "60 / 100")
        self.panel.handle("app.changed", {"app": {"active_session_id": None}})
        self.assertEqual(self.frames(), [{"event": "ui.set_status_items", "params": {"items": []}}])
        self.panel.handle("core.session_updated", {"session": session("member", "alpha", 81)})
        stats = [n for n in self.walk({"kind": "root", "children": self.root()}) if n["kind"] == "stat"]
        self.assertEqual(stats[0]["value"], "81 / 100")
        self.panel.handle("core.session_deleted", {"session_id": "member"})
        self.assertEqual(self.root()[2]["selected"], "quota")
        self.panel.handle("app.focus_changed", focus("command"))
        stats = [n for n in self.walk({"kind": "root", "children": self.root()}) if n["kind"] == "stat"]
        self.assertEqual(stats[0]["value"], "10 / 100")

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
        self.panel.handle("ui.action", {"action_id": "set_page", "payload": {"value": "context"}})
        self.root()
        for request in requests:
            self.panel.handle_reply({"id": request["id"], "ok": True, "result": {}})
            stats = [n for n in self.walk({"kind": "root", "children": self.root()}) if n["kind"] == "stat"]
            self.assertEqual(stats[0]["value"], "60 / 100")

    def test_hidden_popover_uses_latest_focus_when_reopened(self):
        self.panel.handle("ui.slot_state", {"slot": "popover", "visible": False})
        self.reply(focus("member"))
        self.panel.handle("app.focus_changed", focus(runners=("alpha",)))
        self.assertEqual(self.frames(), [])
        self.panel.handle("ui.slot_state", {"slot": "popover", "visible": True})
        cards = [node for node in self.root() if node.get("key", "").startswith("quota-card-")]
        self.assertEqual(cards[0]["children"][0]["children"][1]["value"], "alpha")

    def test_empty_session_shortcut_and_close(self):
        self.reply(focus("command"))
        self.root()
        self.panel.handle("core.usage_updated", {"session_id": "command", "usage": {"updated_at_ms": 42}})
        root = self.root()
        self.assertEqual(root[2]["selected"], "quota")
        self.panel.handle("ui.action", {"action_id": "set_page", "payload": {"value": "context"}})
        root = self.root()
        self.assertEqual(root[3]["kind"], "empty_state")
        self.assertNotIn("open_analytics", str(root))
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
        root = self.root()
        tabs = root[2]
        self.assertEqual([opt["label"] for opt in tabs["options"]], ["额度", "上下文", "缓存", "性能"])
        self.panel.handle("ui.action", self.footer[0])
        root = self.root()
        self.assertEqual([item["id"] for item in self.footer if item["active"]], ["context"])
        self.assertTrue(any(n["kind"] == "chart" and n["variant"] == "ring"
                            for n in self.walk({"kind": "root", "children": root})))
        self.assertTrue(root[-1]["value"].endswith(" 更新"))
        self.panel.handle("ui.action", {"action_id": tabs["action_id"], "payload": {"value": "perf"}})
        root = self.root()
        self.assertEqual([item["id"] for item in self.footer if item["active"]], ["perf"])
        self.assertEqual([card["children"][0]["value"] for card in root[3]["children"]], ["1.18s", "48.2"])
        self.panel.handle("ui.action", self.footer[1])
        cache_root = self.root()
        self.assertEqual(cache_root[2]["selected"], "cache")
        self.assertEqual([item["id"] for item in self.footer if item["active"]], ["cache"])
        self.assertTrue(any(n["kind"] == "chart" and n["variant"] == "ring"
                            for n in self.walk({"kind": "root", "children": cache_root})))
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
        self.panel.handle("ui.action", {"action_id": "set_page", "payload": {"value":"quota"}})
        root = self.root()
        self.assertTrue(self.footer[-1]["active"])
        card = next(n for n in root if n.get("key") == "quota-card-other")
        self.assertEqual(card["children"][0]["children"][-1]["label"], "告急")
        meter = card["children"][1]
        self.assertEqual(meter["kind"], "chart")
        self.assertEqual(meter["variant"], "meter")
        self.assertEqual([item["color"] for item in meter["items"]],
                         ["$status.warning", "$status.error", "$accent"])
        self.assertEqual([item["value_label"] for item in meter["items"]],
                         ["20%", "5%", "92%"])
        self.assertNotEqual(meter["items"][0]["title"], meter["items"][1]["title"])
        self.panel.handle("ui.action", {"action_id": "quota_page", "payload": {"delta": 1}})
        card = next(n for n in self.root() if n.get("key") == "quota-card-other")
        self.assertEqual([(item["value_label"], item["color"]) for item in card["children"][1]["items"]],
                         [("0%", "$status.error")])

    def tab(self):
        frames = [f for f in self.frames() if f["params"].get("slot") == "command_tab"]
        root = frames[-1]["params"]["root"]
        nodes = [root]
        for node in nodes:
            nodes.extend(node.get("children", []))
            if node["kind"] == "progress":
                self.assertTrue(0 <= node["value"] <= 1)
        return nodes

    def test_initial_history_hidden_tab_and_deletion(self):
        self.panel.ledger.db.close()
        self.panel.handle("host.init", {
            "protocol_version": 3, "app": {}, "settings": {"default_analysis_days": "3"},
            "snapshot": {"sessions": [{"id": "old", "title": "旧标题", "workspace_id": "w",
                                       "usage": {"session_total": {"total_tokens": 50}}}],
                         "workspaces": [{"id": "w", "name": "项目甲"}]},
        })
        self.assertEqual(len(self.frames()), 2)
        visible = {"slot": "command_tab", "visible": True}
        self.panel.handle("ui.slot_state", visible)
        nodes = self.tab()
        self.assertTrue(any(n["kind"] == "empty_state" for n in nodes))
        self.assertTrue(any(n.get("selected") == "3" for n in nodes))
        self.panel.handle("ui.action", next(n for n in nodes if n.get("label") == "查看存量历史累计"))
        nodes = self.tab()
        self.assertTrue(any(n.get("value") == "50" for n in nodes))
        self.assertTrue(any("项目甲" in str(n.get("value")) for n in nodes))
        self.panel.handle("ui.slot_state", dict(visible, visible=False))
        self.panel.handle("core.usage_updated", {"session_id": "old", "usage": {"session_total": {"total_tokens": 72}}})
        self.assertEqual(self.frames(), [])
        self.panel.handle("ui.slot_state", visible)
        nodes = self.tab()
        self.assertTrue(any(n.get("value") == "72" for n in nodes))
        link = next(n for n in nodes if n.get("action_id") == "analysis_session")
        self.panel.handle("core.session_deleted", {"session_id": "old"})
        nodes = self.tab()
        self.assertNotIn("旧标题", str(nodes))
        self.assertIn("已删除会话", str(nodes))
        self.assertNotIn("analysis_session", str(nodes))
        self.panel.handle("ui.action", link)
        self.assertEqual(self.frames(), [])
        self.assertIsNone(self.panel.ledger.db.execute("SELECT title FROM session_watermarks").fetchone()[0])

    def test_inline_filter_pages_and_repaint(self):
        self.panel.ledger.workspaces = {str(i): f"项目 {i}" for i in range(8)}
        visible = {"slot": "command_tab", "visible": True}
        self.panel.handle("ui.slot_state", visible)
        trigger = next(n for n in self.tab() if n.get("label") == "全部工作区")
        self.panel.handle("ui.action", trigger)
        nodes = self.tab()
        self.assertEqual(sum(n.get("action_id") == "analysis_workspace" for n in nodes), 6)
        self.panel.handle("ui.action", next(n for n in nodes if n.get("label") == "下一页"))
        self.tab()
        self.panel.handle("ui.slot_state", visible)
        self.panel.handle("ui.action", next(n for n in self.tab() if n.get("label") == "项目 7"))
        nodes = self.tab()
        self.assertEqual(next(n["label"] for n in nodes if n.get("key") == "analysis_workspace"), "项目 7")
        self.assertFalse(any(n.get("action_id") == "analysis_workspace" for n in nodes))
        self.panel.handle("ui.action", trigger)
        self.panel.handle("ui.action", next(n for n in self.tab() if n.get("label") == "全部工作区"))
        self.assertEqual(self.panel.analysis.workspace, "*")

    def test_dialog_and_failed_refresh(self):
        self.panel.handle("ui.slot_state", {"slot": "command_tab", "visible": True})
        self.tab()
        for days in (5, None, 0, 366, 1.5, True, "error"):
            self.panel.handle("ui.action", {"action_id": "analysis_custom"})
            dialog, = self.frames()
            self.assertEqual(dialog["method"], "ui.show_dialog")
            self.panel.handle_reply({"id": dialog["id"], "ok": days != "error",
                                     "result": {"submitted": days is not None, "values": {"days": days}}})
            if days == 5:
                self.assertIn("自定义 · 5天", str(self.tab()))
            elif days is None:
                self.assertEqual(self.frames(), [])
            else:
                self.assertEqual(self.frames()[0]["event"], "app.toast")
            self.assertEqual(self.panel.analysis.days, 5)
        self.panel.handle("ui.action", {"action_id": "refresh_accounts"})
        requests = [f for f in self.frames() if f.get("method") == "core.refresh_account"]
        for req in requests:
            self.panel.handle_reply({"id": req["id"], "ok": False})
        self.assertFalse(self.panel.refresh_requests)
        frames = self.frames()
        self.assertTrue(any(f.get("event") == "app.toast" for f in frames))
        buttons = list(self.walk(frames[-1]["params"]["root"]))
        self.assertFalse(next(n for n in buttons if n.get("action_id") == "refresh_accounts")["disabled"])

    def test_double_delivery_metrics_replay_and_paging(self):
        now = int(usage.time.time() * 1000)
        for i in range(21):
            item = {"id": str(i), "runner_id": "alpha", "model": "fallback", "title": f"对话{i}"}
            self.panel.handle("core.session_updated", {"session": item.copy()})
            data = {"updated_at_ms": now - i * DAY, "session_total": {"total_tokens": 100 + i}}
            self.panel.handle("core.usage_updated", {"session_id": str(i), "usage": data})
            self.panel.handle("core.session_updated", {"session": dict(item, usage=data, status="running")})
            self.panel.handle("core.session_updated", {"session": dict(item, usage=dict(data, last_turn_metrics={"ttft_ms": 10}))})
        self.assertEqual(self.panel.ledger.analyze(0, now)["samples"], 21)
        self.panel.handle("ui.slot_state", {"slot": "command_tab", "visible": True})
        self.tab()
        self.panel.handle("ui.action", {"action_id": "analysis_days", "payload": {"value": "0"}})
        nodes = self.tab()
        self.assertEqual(sum(n.get("action_id") == "analysis_session" for n in nodes), 20)
        daily_bar = next(n for n in nodes if n.get("key") == "analysis-daily-bar")
        self.assertEqual(len(daily_bar["groups"]), 7)
        for section in ("ranking", "daily"):
            self.panel.handle("ui.action", next(n for n in nodes if n.get("label") == "下一页"
                                                and n["payload"]["section"] == section))
            nodes = self.tab()
        self.assertEqual(sum(n.get("action_id") == "analysis_session" for n in nodes), 1)
        daily_bar = next(n for n in nodes if n.get("key") == "analysis-daily-bar")
        self.assertEqual(len(daily_bar["groups"]), 7)


DAY = 86_400_000


class LedgerTests(unittest.TestCase):
    def setUp(self):
        self.now = int(usage.time.time() * 1000)
        self.item = {"id": "old", "runner_id": "alpha", "model": "fallback", "workspace_id": "w",
                     "title": "旧标题", "has_bot_prompt": True, "origin": {"type": "local"}}

    def ledger(self, directory=None, sessions=None):
        book = usage.Ledger(directory, sessions or {}, {}, {"w": "项目"})
        self.addCleanup(lambda: book.db.close())
        return book

    def test_baseline_restart_and_crossing_catchup(self):
        with TemporaryDirectory() as directory:
            def restart(stamp, total):
                data = dict(updated_at_ms=stamp, session_total={"total_tokens": total})
                return self.ledger(directory, {"old": dict(self.item, usage=data)})

            book = restart(self.now - 30*DAY, 1_000_000)
            self.assertEqual(book.db.execute("PRAGMA journal_mode").fetchone()[0], "wal")
            start = book.tracking_started_at_ms
            self.assertEqual(book.analyze(1, self.now)["samples"], 0)
            book.record_session_usage(self.item, {"updated_at_ms": self.now-100, "session_total": {"total_tokens": 1_000_010}})
            self.assertEqual(book.analyze(1, self.now)["total_tokens"], 10)
            book.db.close()
            book = restart(self.now-50, 900_000)
            self.assertEqual(book.tracking_started_at_ms, start)
            book.db.close()
            book = restart(self.now, 1_000_015)
            self.assertEqual(book.analyze(1, self.now)["total_tokens"], 15)
            self.assertEqual(book.analyze(0, self.now, cumulative=True)["total_tokens"], 1_000_015)
            book.db.close()
            book = restart(self.now+2*DAY, 1_000_035)
            report = book.analyze(1, self.now+2*DAY)
            self.assertTrue(report["has_cross_window_catchup"])
            self.assertEqual(report["catchup_tokens"], 20)
            self.assertEqual(report["days"], [])
            self.assertEqual(book.analyze(0, self.now)["total_tokens"], 15)
            book.db.close()
            book = self.ledger(directory)
            item = book.analyze(0, self.now)["sessions"][0]
            self.assertTrue(item["deleted"])
            self.assertIsNone(item["title"])

    def test_sparse_fields_regression_same_timestamp_and_filters(self):
        book = self.ledger()
        def update(offset, **total):
            book.record_session_usage(self.item, dict(session_total=total, updated_at_ms=self.now+offset, model="actual"))

        book.record_session_usage(self.item, {"last_turn": {"total_tokens": 100}, "context": {"used_tokens": 20}})
        self.assertEqual(book.analyze(0, self.now)["samples"], 0)
        update(-10, input_tokens=100, cached_input_tokens=40, cache_write_tokens=8,
               total_tokens=120, output_tokens=20, reasoning_tokens=15)
        update(-11, total_tokens=999)
        update(-10, input_tokens=110, total_tokens=130, cached_input_tokens=None)
        update(-5, input_tokens=80, total_tokens=200)
        update(0, input_tokens=130, total_tokens=150, cached_input_tokens=50)
        report = book.analyze(1, self.now, workspace="w", runner="alpha", source="participated")
        self.assertEqual(report["samples"], 3)
        self.assertEqual(report["total_tokens"], 150)
        self.assertEqual(report["uncached"], 60)
        self.assertAlmostEqual(report["hit_rate"], 40.0)
        self.assertEqual((report["cache_write_tokens"], report["output_tokens"], report["reasoning_tokens"]), (8, 20, 15))
        self.assertEqual(report["groups"][0]["name"], "actual")
        self.assertEqual(book.analyze(1, self.now, source="bot")["samples"], 0)

    def test_unknown_zero_and_window_boundary(self):
        book = self.ledger()
        book.record_session_usage(self.item, dict(updated_at_ms=self.now-DAY,
                                  session_total=dict(input_tokens=0, cached_input_tokens=0, total_tokens=1)))
        report = book.analyze(1, self.now)
        self.assertIsNone(report["hit_rate"])
        self.assertEqual(report["uncached"], 0)
        self.assertIsNone(report["output_tokens"])
        self.assertEqual(book.analyze(1, self.now+1)["samples"], 0)

    def test_storage_errors_recover_in_memory(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "usage_ledger.sqlite3"
            path.write_bytes(b"not a sqlite database")
            for location in (directory, path, None):
                book = self.ledger(location)
                self.assertTrue(book.degraded_reason)
                self.assertEqual(book.db.execute("PRAGMA database_list").fetchone()[2], "")
            path.unlink()
            book = self.ledger(directory)
            book.db.execute("PRAGMA query_only=ON")
            book.record_session_usage(self.item, dict(session_total=dict(total_tokens=2), updated_at_ms=self.now))
            self.assertTrue(book.degraded_reason)
            self.assertEqual(book.analyze(1, self.now)["total_tokens"], 2)

    def test_quota_windows_throttling_reset_and_plan_changes(self):
        book = self.ledger()
        def snapshot(minutes, left, reset=100, plan="pro", state="ok"):
            book.record_account(dict(runner_id="alpha", plan={"id": plan}, state=state,
                updated_at_ms=self.now-(60-minutes)*60000, limits=[
                    dict(id="shared", window_minutes=window, used_percent=100-left,
                         resets_at_ms=reset if window == 300 else 100) for window in (300, 10080)]))

        snapshot(0, 88)
        snapshot(14, 88)
        snapshot(15, 88)
        snapshot(20, 64, 400000)
        weekly = ("alpha", "shared", 10080)
        short = ("alpha", "shared", 300)
        report = book.analyze_account_deltas(100, self.now)
        self.assertEqual(book.db.execute("SELECT COUNT(*) FROM account_snapshots").fetchone()[0], 6)
        self.assertEqual(report[weekly]["delta"], -24)
        self.assertTrue(report[weekly]["exceeds_retention"])
        self.assertEqual(report[weekly]["sample_start_ms"], self.now-3600000)
        self.assertEqual(report[weekly]["sample_end_ms"], self.now-2400000)
        self.assertEqual(report[short]["label"], "已重置周期")
        snapshot(30, 85)
        snapshot(35, 50)
        self.assertEqual(book.analyze_account_deltas(1, self.now)[weekly]["label"], "已重置周期")
        snapshot(40, 50, plan="new")
        self.assertEqual(book.analyze_account_deltas(1, self.now)[weekly]["label"], "套餐变更")
        book.record_account(dict(runner_id="alpha", state="error", updated_at_ms=self.now, limits=[]))
        self.assertIsNone(book.analyze_account_deltas(1, self.now)[weekly]["delta"])

    def test_cache_missing_recovery_and_resync(self):
        book = self.ledger()

        def update(stamp, **total):
            book.record_session_usage(self.item, dict(session_total=total, updated_at_ms=stamp))

        update(self.now - 2 * DAY, input_tokens=100, cached_input_tokens=10, total_tokens=100)
        update(self.now - DAY - 1000, input_tokens=200, cached_input_tokens=None, total_tokens=200)
        update(self.now, input_tokens=210, cached_input_tokens=100, total_tokens=210)
        recent = book.analyze(1, self.now)
        self.assertIsNone(recent["hit_rate"])
        self.assertIsNone(recent["uncached"])
        self.assertEqual(recent["total_tokens"], 10)

        update(self.now + 1000, input_tokens=310, cached_input_tokens=180, total_tokens=310)
        recovered = book.analyze(1, self.now + 1000)
        self.assertEqual(recovered["uncached"], 20)
        self.assertAlmostEqual(recovered["hit_rate"], 80.0)
        self.assertEqual(recovered["total_tokens"], 110)

        # 首帧即一侧缺失时，下一完整帧仅恢复同步，第三帧开始计入命中率。
        other = dict(self.item, id="first-partial")
        book.record_session_usage(other, dict(updated_at_ms=self.now + 2000,
                                              session_total=dict(input_tokens=100, cached_input_tokens=None)))
        book.record_session_usage(other, dict(updated_at_ms=self.now + 3000,
                                              session_total=dict(input_tokens=200, cached_input_tokens=50)))
        only_partial = book.analyze(1, self.now + 3000)
        self.assertEqual(only_partial["uncached"], 20)
        self.assertAlmostEqual(only_partial["hit_rate"], 80.0)
        book.record_session_usage(other, dict(updated_at_ms=self.now + 4000,
                                              session_total=dict(input_tokens=300, cached_input_tokens=130)))
        resumed = book.analyze(1, self.now + 4000)
        self.assertEqual(resumed["uncached"], 40)
        self.assertAlmostEqual(resumed["hit_rate"], 80.0)

    def legacy_db(self, directory):
        db_path = Path(directory) / "usage_ledger.sqlite3"
        conn = sqlite3.connect(db_path)
        conn.executescript("""
            CREATE TABLE ledger_meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
            INSERT INTO ledger_meta VALUES('tracking_started_at_ms', '1');
            CREATE TABLE session_watermarks(
                session_id TEXT PRIMARY KEY, title TEXT, workspace_name TEXT,
                workspace_id TEXT, runner_id TEXT, model TEXT, origin_type TEXT, bot_id TEXT,
                has_bot_prompt INTEGER NOT NULL DEFAULT 0,
                last_input INTEGER, last_cached_input INTEGER, last_cache_write INTEGER,
                last_output INTEGER, last_reasoning INTEGER, last_total INTEGER,
                last_usage_updated_at_ms INTEGER, last_seen_at_ms INTEGER, deleted INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE usage_deltas(
                id INTEGER PRIMARY KEY AUTOINCREMENT, timestamp_ms INTEGER NOT NULL, day_key TEXT NOT NULL,
                entry_kind TEXT NOT NULL, span_start_ms INTEGER, session_id TEXT NOT NULL,
                workspace_id TEXT, runner_id TEXT, model TEXT, origin_type TEXT, bot_id TEXT,
                has_bot_prompt INTEGER NOT NULL DEFAULT 0,
                input_tokens INTEGER, cached_input_tokens INTEGER, cache_write_tokens INTEGER,
                output_tokens INTEGER, reasoning_tokens INTEGER, total_tokens INTEGER
            );
        """)
        return conn

    def test_legacy_cache_alignment_replay(self):
        for already_recovered in (True, False):
            with self.subTest(already_recovered=already_recovered), TemporaryDirectory() as directory:
                conn = self.legacy_db(directory)
                # 旧水位会保留缺失前的缓存值，单看水位无法判断两个字段是否同步。
                rows = [(self.now - 2 * DAY, 100, 10), (self.now - DAY, 100, None)]
                if already_recovered:
                    rows.append((self.now, 10, 90))
                conn.executemany("""INSERT INTO usage_deltas(
                    timestamp_ms, day_key, entry_kind, session_id, input_tokens, cached_input_tokens)
                    VALUES(?, '2026-12-21', 'realtime', 'old', ?, ?)""", rows)
                conn.execute("""INSERT INTO session_watermarks(
                    session_id, last_input, last_cached_input, last_usage_updated_at_ms)
                    VALUES('old', ?, ?, ?)""", (210, 100, self.now) if already_recovered
                             else (200, 10, self.now - DAY))
                conn.commit()
                conn.close()

                book = self.ledger(directory, {"old": self.item})
                self.assertIsNone(book.degraded_reason)
                if not already_recovered:
                    book.record_session_usage(self.item, dict(updated_at_ms=self.now,
                        session_total=dict(input_tokens=220, cached_input_tokens=20)))
                report = book.analyze(1, self.now)
                self.assertIsNone(report["hit_rate"])
                self.assertIsNone(report["uncached"])
                self.assertAlmostEqual(book.analyze(0, self.now)["hit_rate"], 10.0)
                if not already_recovered:
                    book.record_session_usage(self.item, dict(updated_at_ms=self.now + 1,
                        session_total=dict(input_tokens=260, cached_input_tokens=30)))
                    self.assertAlmostEqual(book.analyze(1, self.now + 1)["hit_rate"], 25.0)

    def test_legacy_db_schema_migration(self):
        with TemporaryDirectory() as directory:
            conn = self.legacy_db(directory)
            conn.execute("""INSERT INTO session_watermarks(
                session_id, title, runner_id, last_input, last_cached_input, last_total, last_usage_updated_at_ms)
                VALUES('old', '旧会话', 'alpha', 100, 40, 100, ?)""", (self.now - 1000,))
            conn.execute("""INSERT INTO usage_deltas(
                timestamp_ms, day_key, entry_kind, session_id, runner_id,
                input_tokens, cached_input_tokens, total_tokens)
                VALUES(?, '2026-12-21', 'realtime', 'old', 'alpha', 100, 40, 100)""", (self.now - 1000,))
            conn.commit()
            conn.close()

            book = self.ledger(directory, {"old": dict(self.item, usage={})})
            watermark_cols = {r[1] for r in book.db.execute("PRAGMA table_info(session_watermarks)")}
            delta_cols = {r[1] for r in book.db.execute("PRAGMA table_info(usage_deltas)")}
            self.assertIn("cached_synced", watermark_cols)
            self.assertIn("cache_rate_valid", delta_cols)
            self.assertEqual(book.db.execute("SELECT cached_synced FROM session_watermarks WHERE session_id='old'").fetchone()[0], 1)
            self.assertEqual(book.db.execute("SELECT cache_rate_valid FROM usage_deltas").fetchone()[0], 1)
            report = book.analyze(1, self.now)
            self.assertAlmostEqual(report["hit_rate"], 40.0)
            book.record_session_usage(self.item, dict(updated_at_ms=self.now,
                                                      session_total=dict(input_tokens=200, cached_input_tokens=120, total_tokens=200)))
            self.assertAlmostEqual(book.analyze(1, self.now)["hit_rate"], 60.0)

    def test_unknown_account_state_ignored_and_real_faults_interrupt(self):
        book = self.ledger()
        key = ("alpha", "quota", 10080)

        def push(offset_ms, state, left=None, limits=None):
            if limits is None:
                limits = [] if left is None else [dict(id="quota", window_minutes=10080, used_percent=100 - left, resets_at_ms=self.now + DAY)]
            book.record_account(dict(runner_id="alpha", plan={"id": "pro"}, state=state,
                                     updated_at_ms=self.now + offset_ms, limits=limits))

        # 正常重启：ok -> unknown -> ok 不落盘 unknown，仍正常计算变化
        push(-3600_000, "ok", 80)
        push(-1800_000, "unknown")
        push(0, "ok", 65)
        self.assertEqual(book.db.execute("SELECT COUNT(*) FROM account_snapshots WHERE state='unknown'").fetchone()[0], 0)
        report = book.analyze_account_deltas(1, self.now)
        self.assertEqual(report[key]["delta"], -15)

        # 兼容历史库已存在的 unknown 行，也不触发采样中断
        book.db.execute("""INSERT INTO account_snapshots(
            timestamp_ms, runner_id, limit_id, window_minutes, state, plan_id, remaining_percent, resets_at_ms, reached)
            VALUES(?, 'alpha', 'quota', 10080, 'unknown', 'pro', NULL, NULL, 0)""", (self.now - 900_000,))
        self.assertEqual(book.analyze_account_deltas(1, self.now)[key]["delta"], -15)

        # 真实异常状态 signed_out 与 error 仍触发采样中断
        for runner, fault in (("beta", "signed_out"), ("gamma", "error")):
            book.record_account(dict(runner_id=runner, plan={"id": "pro"}, state="ok",
                                     updated_at_ms=self.now - 3600_000,
                                     limits=[dict(id="quota", window_minutes=10080, used_percent=20, resets_at_ms=self.now + DAY)]))
            book.record_account(dict(runner_id=runner, plan={"id": "pro"}, state=fault,
                                     updated_at_ms=self.now - 1800_000, limits=[]))
            book.record_account(dict(runner_id=runner, plan={"id": "pro"}, state="ok",
                                     updated_at_ms=self.now,
                                     limits=[dict(id="quota", window_minutes=10080, used_percent=35, resets_at_ms=self.now + DAY)]))
            fault_report = book.analyze_account_deltas(1, self.now)[(runner, "quota", 10080)]
            self.assertIsNone(fault_report["delta"])
            self.assertEqual(fault_report["label"], "采样中断")

    def test_missing_resets_at_exceeding_window_is_incomparable(self):
        book = self.ledger()
        long_key = ("alpha", "short", 300)
        book.record_account(dict(runner_id="alpha", plan={"id": "pro"}, state="ok",
                                 updated_at_ms=self.now - DAY,
                                 limits=[dict(id="short", window_minutes=300, used_percent=20)]))
        book.record_account(dict(runner_id="alpha", plan={"id": "pro"}, state="ok",
                                 updated_at_ms=self.now,
                                 limits=[dict(id="short", window_minutes=300, used_percent=50)]))
        far = book.analyze_account_deltas(3, self.now)[long_key]
        self.assertIsNone(far["delta"])
        self.assertEqual(far["label"], "周期不可比")

        short_key = ("beta", "short", 300)
        book.record_account(dict(runner_id="beta", plan={"id": "pro"}, state="ok",
                                 updated_at_ms=self.now - 2 * 3600_000,
                                 limits=[dict(id="short", window_minutes=300, used_percent=20)]))
        book.record_account(dict(runner_id="beta", plan={"id": "pro"}, state="ok",
                                 updated_at_ms=self.now,
                                 limits=[dict(id="short", window_minutes=300, used_percent=50)]))
        near = book.analyze_account_deltas(1, self.now)[short_key]
        self.assertEqual(near["delta"], -30)


COLOR_TOKENS = {
    "$canvas",
    "$surface.island",
    "$surface.elevated",
    "$surface.inset",
    "$surface.soft",
    "$tint.soft",
    "$tint.selected",
    "$accent",
    "$accent.fg",
    "$accent.text",
    "$border.hairline",
    "$border.highlight",
    "$text.primary",
    "$text.secondary",
    "$status.ok",
    "$status.warning",
    "$status.error",
}
NODE_STYLE_KINDS = {
    "box", "card", "section", "row", "column", "grid",
    "text", "badge", "button", "stat", "progress", "chart", "vector",
}
NODE_STYLE_KEYS = {
    "padding", "margin", "gap", "width", "height", "min_width", "max_width",
    "min_height", "max_height", "flex_grow", "flex_shrink", "position",
    "top", "right", "bottom", "left", "overflow", "bg", "border_color",
    "text_color", "elevation", "opacity", "gradient", "radius", "border_width",
    "inner_highlight", "hover", "active", "transition",
}
INTERACTION_KEYS = {"bg", "border_color", "text_color", "elevation", "opacity", "translate_x", "translate_y"}
ELEVATIONS = {"none", "card", "raised", "floating"}


def validate_color(color, test_case):
    test_case.assertIn(color, COLOR_TOKENS, f"必须使用语义 ColorToken，收到: {color!r}")


def validate_node_style(style, test_case):
    test_case.assertIsInstance(style, dict)
    test_case.assertTrue(set(style) <= NODE_STYLE_KEYS, f"未知 node_style 字段: {set(style) - NODE_STYLE_KEYS}")
    for key in ("bg", "border_color", "text_color"):
        if style.get(key) is not None:
            validate_color(style[key], test_case)
    if style.get("gradient") is not None:
        grad = style["gradient"]
        test_case.assertEqual(set(grad), {"from", "to", "angle_deg"})
        validate_color(grad["from"], test_case)
        validate_color(grad["to"], test_case)
        test_case.assertTrue(-360 <= grad["angle_deg"] <= 360)
    if style.get("elevation") is not None:
        test_case.assertIn(style["elevation"], ELEVATIONS)
    if style.get("inner_highlight") is not None:
        test_case.assertIsInstance(style["inner_highlight"], bool)
    if style.get("transition") is not None:
        tr = style["transition"]
        test_case.assertEqual(set(tr), {"duration", "easing"})
        test_case.assertIn(tr["duration"], {"fast", "normal", "slow"})
        test_case.assertIn(tr["easing"], {"ease", "spring"})
    for state_key in ("hover", "active"):
        if style.get(state_key) is not None:
            inter = style[state_key]
            test_case.assertTrue(set(inter) <= INTERACTION_KEYS)
            for ck in ("bg", "border_color", "text_color"):
                if inter.get(ck) is not None:
                    validate_color(inter[ck], test_case)
            if inter.get("elevation") is not None:
                test_case.assertIn(inter["elevation"], ELEVATIONS)


def validate_chart(node, test_case):
    variant = node["variant"]
    if variant == "ring":
        test_case.assertTrue(set(node) <= {"kind", "variant", "key", "node_style", "value", "color",
                                           "ring_width", "size", "value_label", "subtitle"})
        test_case.assertTrue(0.0 <= node["value"] <= 1.0)
        validate_color(node["color"], test_case)
        if node.get("size") is not None:
            test_case.assertTrue(1 <= node["size"] <= 4096)
        if node.get("ring_width") is not None:
            test_case.assertTrue(1 <= node["ring_width"] <= 128)
    elif variant == "bar":
        test_case.assertTrue(set(node) <= {"kind", "variant", "key", "node_style", "groups",
                                           "stacked", "height", "max_value"})
        groups = node["groups"]
        test_case.assertTrue(1 <= len(groups) <= 256)
        total_series = 0
        for group in groups:
            test_case.assertEqual(set(group), {"label", "series"})
            test_case.assertTrue(1 <= len(group["series"]) <= 256)
            total_series += len(group["series"])
            for seg in group["series"]:
                test_case.assertTrue(set(seg) <= {"label", "value", "color"})
                test_case.assertTrue(0 <= seg["value"] <= 1_000_000_000)
                validate_color(seg["color"], test_case)
        test_case.assertLessEqual(total_series, 256)
    elif variant == "sparkline":
        test_case.assertTrue(set(node) <= {"kind", "variant", "key", "node_style", "points",
                                           "color", "area", "height"})
        points = node["points"]
        test_case.assertTrue(2 <= len(points) <= 256)
        for pt in points:
            test_case.assertTrue(-1_000_000_000 <= pt <= 1_000_000_000)
        validate_color(node["color"], test_case)
    elif variant == "meter":
        test_case.assertTrue(set(node) <= {"kind", "variant", "key", "node_style", "items"})
        items = node["items"]
        test_case.assertTrue(1 <= len(items) <= 256)
        for item in items:
            test_case.assertTrue(set(item) <= {"title", "value", "color", "value_label", "reset"})
            test_case.assertTrue(0.0 <= item["value"] <= 1.0)
            validate_color(item["color"], test_case)
    else:
        test_case.fail(f"未知 chart variant: {variant!r}")


def validate_tree(root, test_case):
    nodes = [root]
    index = 0
    while index < len(nodes):
        node = nodes[index]
        index += 1
        kind = node["kind"]
        if "node_style" in node and node["node_style"] is not None:
            test_case.assertIn(kind, NODE_STYLE_KINDS, f"{kind} 不允许携带 node_style")
            validate_node_style(node["node_style"], test_case)
        if kind == "chart":
            validate_chart(node, test_case)
        if kind == "text" and node.get("style") is not None:
            test_case.assertIsInstance(node["style"], str)
        nodes.extend(node.get("children", []))
    return nodes


class SurfaceAndSchemaTests(unittest.TestCase):
    def setUp(self):
        self.panel = usage.UsagePanel()
        self.addCleanup(lambda: self.panel.ledger.db.close())
        self.output = io.StringIO()
        redirect = redirect_stdout(self.output)
        redirect.__enter__()
        self.addCleanup(redirect.__exit__, None, None, None)
        now = int(usage.time.time() * 1000)
        self.panel.handle("host.init", {
            "protocol_version": 3,
            "app": {"active_view": "command", "active_session_id": "s1"},
            "settings": {"default_analysis_days": "7"},
            "snapshot": {
                "sessions": [{
                    "id": "s1", "title": "示例会话", "runner_id": "alpha", "workspace_id": "w1",
                    "usage": {
                        "updated_at_ms": now - DAY,
                        "context": {"used_tokens": 45000, "window_tokens": 100000},
                        "last_turn": {"input_tokens": 10000, "cached_input_tokens": 7500, "output_tokens": 800},
                        "last_turn_metrics": {"ttft_ms": 620, "output_tps": 52.3},
                        "session_total": {"input_tokens": 20000, "cached_input_tokens": 12000,
                                          "output_tokens": 2000, "total_tokens": 22000},
                    },
                }],
                "workspaces": [{"id": "w1", "name": "工作区一"}],
                "runners": [{"id": "alpha", "display_name": "Alpha", "available": True}],
                "accounts": [{"runner_id": "alpha", "state": "ok", "plan": {"label": "Pro"},
                              "limits": [{"id": "week", "label": "每周额度", "window_minutes": 10080,
                                          "used_percent": 35}]}],
            },
        })
        req = self.frames()[0]
        self.panel.handle_reply({"id": req["id"], "ok": True, "result": focus("s1", ("alpha",))})
        self.frames()
        # 写入两天增量以触发真实趋势点
        self.panel.handle("core.usage_updated", {
            "session_id": "s1",
            "usage": {
                "updated_at_ms": now,
                "context": {"used_tokens": 55000, "window_tokens": 100000},
                "last_turn": {"input_tokens": 12000, "cached_input_tokens": 9000, "output_tokens": 900},
                "last_turn_metrics": {"ttft_ms": 580, "output_tps": 55.1},
                "session_total": {"input_tokens": 30000, "cached_input_tokens": 20000,
                                  "output_tokens": 3500, "total_tokens": 33500},
            },
        })
        self.frames()

    def frames(self):
        rows = self.output.getvalue().splitlines()
        self.output.seek(0)
        self.output.truncate()
        return [json.loads(line) for line in rows]

    def test_manifest_declares_progressive_surfaces_and_scope(self):
        import re
        manifest_path = Path(__file__).resolve().parents[1] / "plugin.toml"
        raw = manifest_path.read_text(encoding="utf-8")
        try:
            import tomllib
            data = tomllib.loads(raw)
            slots = data["slots"]
            panel_header = data.get("panel_header", True)
            action = data["entries"]["header_actions"][0]
        except ModuleNotFoundError:
            slots = re.findall(r'"([^"]+)"', re.search(r'^slots\s*=\s*\[([^\]]+)\]', raw, re.M).group(1))
            match = re.search(r'^panel_header\s*=\s*(true|false)', raw, re.M)
            panel_header = (match.group(1) == "true") if match else True
            block = re.search(r'\[\[entries\.header_actions\]\](.*?)(?=\n\[|\Z)', raw, re.S).group(1)
            action = {
                "id": re.search(r'^id\s*=\s*"([^"]+)"', block, re.M).group(1),
                "mode": re.search(r'^mode\s*=\s*"([^"]+)"', block, re.M).group(1),
                "scope": re.search(r'^scope\s*=\s*"([^"]+)"', block, re.M).group(1),
                "requires": re.findall(r'"([^"]+)"', re.search(r'^requires\s*=\s*\[([^\]]+)\]', block, re.M).group(1)),
                "surfaces": re.findall(r'"([^"]+)"', re.search(r'^surfaces\s*=\s*\[([^\]]+)\]', block, re.M).group(1)),
            }
        self.assertEqual(slots, ["popover", "right_panel", "command_tab"])
        self.assertFalse(panel_header)
        self.assertEqual(action["id"], "usage_summary")
        self.assertEqual(action["mode"], "popover")
        self.assertEqual(action["scope"], "context")
        self.assertEqual(action["requires"], ["runners"])
        self.assertEqual(action["surfaces"], ["card", "panel", "tab"])

    def test_surface_changed_drives_card_panel_and_tab_without_open_callbacks(self):
        # 忽略无关 entry_id
        self.panel.handle("ui.surface_changed", {"entry_id": "other", "mode": "panel", "visible": True})
        self.assertEqual(self.frames(), [])

        # card 态 (popover)
        self.panel.handle("ui.surface_changed", {"entry_id": "usage_summary", "mode": "card", "visible": True})
        frames = self.frames()
        events = [f["event"] for f in frames]
        self.assertNotIn("ui.set_popover", events)
        self.assertNotIn("ui.set_right_panel", events)
        self.assertNotIn("ui.set_command_tab", events)
        pop_root = next(f["params"]["root"] for f in frames if f["event"] == "ui.render")
        pop_nodes = validate_tree(pop_root, self)
        self.assertFalse(any(n["kind"] == "scroll" for n in pop_nodes))
        self.assertEqual(next(n["selected"] for n in pop_nodes if n["kind"] == "segmented"), "quota")
        self.assertIn("runner:alpha", str(pop_root))
        self.assertTrue(any(n.get("node_style", {}).get("inner_highlight") is True for n in pop_nodes))
        self.assertTrue(any(n.get("node_style", {}).get("elevation") == "card" for n in pop_nodes))
        self.assertTrue(any(n.get("node_style", {}).get("hover") for n in pop_nodes))
        self.assertNotIn("open_analytics", str(pop_nodes))

        # 切换到 quota 分页验证 meter
        self.panel.handle("ui.action", {"action_id": "set_page", "payload": {"value": "quota"}})
        quota_root = next(f["params"]["root"] for f in self.frames() if f["event"] == "ui.render")
        quota_nodes = validate_tree(quota_root, self)
        self.assertTrue(any(n["kind"] == "chart" and n["variant"] == "meter" for n in quota_nodes))

        # panel 态 (right_panel)
        self.panel.handle("ui.surface_changed", {"entry_id": "usage_summary", "mode": "panel", "visible": True})
        frames = self.frames()
        self.assertEqual([f["event"] for f in frames], ["ui.render"])
        self.assertEqual(frames[0]["params"]["slot"], "right_panel")
        panel_root = frames[0]["params"]["root"]
        panel_nodes = validate_tree(panel_root, self)
        self.assertTrue(panel_root.get("grow"))
        self.assertEqual(panel_root.get("node_style", {}).get("gap"), 0)
        self.assertEqual(len(panel_root["children"]), 3)
        panel_header, divider, scroll = panel_root["children"]
        self.assertEqual(panel_header["key"], "right-panel-header")
        self.assertEqual(panel_header["node_style"]["height"], 42)
        self.assertEqual(panel_header["node_style"]["flex_shrink"], 0)
        self.assertTrue(any(n.get("action_id") == "close_right_panel" for n in panel_header["children"]))
        self.assertEqual(divider["kind"], "divider")
        self.assertEqual(scroll["kind"], "scroll")
        self.assertTrue(scroll.get("grow"))
        self.assertEqual(scroll["children"][0]["node_style"]["padding"], [12, 12, 16, 12])
        rings = [n for n in panel_nodes if n["kind"] == "chart" and n["variant"] == "ring"]
        bars = [n for n in panel_nodes if n["kind"] == "chart" and n["variant"] == "bar"]
        meters = [n for n in panel_nodes if n["kind"] == "chart" and n["variant"] == "meter"]
        self.assertEqual(len(rings), 2)
        self.assertEqual(len(bars), 1)
        self.assertEqual(len(bars[0]["groups"]), 7)
        self.assertEqual(len(meters), 1)
        self.assertTrue(any(n.get("action_id") == "close_right_panel" for n in panel_nodes))

        # right_panel 收到实时更新会刷新
        self.panel.handle("core.account_updated", {
            "account": {"runner_id": "alpha", "state": "ok", "plan": {"label": "Pro"},
                        "limits": [{"id": "week", "label": "每周额度", "window_minutes": 10080,
                                    "used_percent": 82}]},
        })
        rp_frames = [f for f in self.frames() if f["event"] == "ui.render" and f["params"]["slot"] == "right_panel"]
        self.assertEqual(len(rp_frames), 1)
        rp_nodes = validate_tree(rp_frames[0]["params"]["root"], self)
        meter = next(n for n in rp_nodes if n["kind"] == "chart" and n["variant"] == "meter")
        self.assertEqual(meter["items"][0]["color"], "$status.warning")

        self.assertNotIn("maximize-2", str(panel_root))
        self.assertNotIn("open_analytics", str(panel_root))
        self.panel.handle("ui.surface_changed", {"entry_id": "usage_summary", "mode": "tab", "visible": True})
        frame, = self.frames()
        tab_nodes = validate_tree(frame["params"]["root"], self)
        self.assertEqual({n["variant"] for n in tab_nodes if n["kind"] == "chart"},
                         {"ring", "sparkline", "bar", "meter"})
        self.assertEqual([n["label"] for n in tab_nodes if n["kind"] == "stat"],
                         ["总 Token", "未命中输入", "缓存命中率", "输出与推理 Token"])
        self.assertTrue(any(n.get("key") == "analysis-breakdown" and n["variant"] == "meter" for n in tab_nodes))

        # 关闭 right_panel 动作
        self.panel.handle("ui.action", {"action_id": "close_right_panel", "slot": "right_panel"})
        self.assertEqual(self.frames(), [{"event": "ui.set_right_panel", "params": {"open": False}}])

        # tab 态通过 ui.surface_changed 通知刷新
        self.panel.handle("ui.surface_changed", {"entry_id": "usage_summary", "mode": "tab", "visible": True})
        frames = self.frames()
        self.assertEqual(len(frames), 1)
        self.assertEqual(frames[0]["params"]["slot"], "command_tab")
        validate_tree(frames[0]["params"]["root"], self)

    def test_chart_clamping_and_no_hardcoded_hex(self):
        import re
        from analytics_ui import clamp_bar_value, clamp_ratio, clamp_spark_point
        self.assertEqual(clamp_ratio(float("nan")), 0.0)
        self.assertEqual(clamp_ratio(-0.5), 0.0)
        self.assertEqual(clamp_ratio(1.8), 1.0)
        self.assertEqual(clamp_ratio(float("inf")), 0.0)
        self.assertEqual(clamp_bar_value(5_000_000_000), 1_000_000_000.0)
        self.assertEqual(clamp_bar_value(-10), 0.0)
        self.assertEqual(clamp_spark_point(-5_000_000_000), -1_000_000_000.0)

        plugin_dir = Path(__file__).resolve().parents[1]
        for py_file in ("main.py", "analytics_ui.py"):
            content = (plugin_dir / py_file).read_text(encoding="utf-8")
            self.assertIsNone(re.search(r"#[0-9a-fA-F]{3,8}\b", content), f"{py_file} 不应包含硬编码十六进制色值")

    def test_surface_changed_false_does_not_disable_aggregated_slot_refresh(self):
        # 聚合 slot_state 为可见时，收到单视口 surface_changed(visible=false) 不得停止刷新。
        self.panel.handle("ui.slot_state", {"slot": "popover", "visible": True})
        self.panel.handle("ui.slot_state", {"slot": "right_panel", "visible": True})
        self.panel.handle("ui.slot_state", {"slot": "command_tab", "visible": True})
        self.frames()

        for mode in ("card", "panel", "tab"):
            self.panel.handle("ui.surface_changed", {"entry_id": "usage_summary", "mode": mode, "visible": False})
        self.assertTrue(self.panel.popover_visible)
        self.assertTrue(self.panel.panel_visible)
        self.assertTrue(self.panel.tab_visible)

        self.panel.handle("core.account_updated", {
            "account": {"runner_id": "alpha", "state": "ok", "plan": {"label": "Pro"},
                        "limits": [{"id": "week", "label": "每周额度", "window_minutes": 10080,
                                    "used_percent": 66}]},
        })
        rendered_slots = {
            f["params"]["slot"] for f in self.frames() if f.get("event") == "ui.render"
        }
        self.assertEqual(rendered_slots, {"popover", "right_panel", "command_tab"})

    def test_runner_selection_three_windows_and_folded_history(self):
        self.panel.runners["beta"] = {"id": "beta", "display_name": "Beta", "available": True}
        for runner in ("alpha", "beta"):
            self.panel.accounts[runner] = dict(runner_id=runner, state="ok", plan=dict(label="Pro"), limits=[
                dict(id=f"{runner}-{i}", label=f"{runner}-{i}", used_percent=65 + i * 10) for i in range(3)
            ])
        self.panel.handle("app.focus_changed", focus("s1", ("alpha", "beta")))
        self.panel.handle("ui.slot_state", {"slot": "popover", "visible": True})

        def tree(slot):
            root, = [f["params"]["root"] for f in self.frames() if f.get("event") == "ui.render"
                     and f["params"]["slot"] == slot]
            return validate_tree(root, self)

        nodes = tree("popover")
        self.assertNotIn("quota_page", str(nodes))
        self.assertNotIn("maximize-2", str(nodes))
        self.assertEqual([n["size"] for n in nodes if n["kind"] == "dot"], [6, 6])
        self.assertCountEqual([n["name"] for n in nodes if n["kind"] == "icon" and n["name"].startswith("runner:")],
                         ["runner:alpha", "runner:beta"])
        self.assertEqual(len(next(n["items"] for n in nodes if n.get("variant") == "meter")), 3)
        summary = next(n for n in nodes if n.get("height") == 31)
        self.assertIn("最低剩余 15%", str(summary))
        self.panel.handle("ui.action", summary)
        nodes = tree("popover")
        self.assertIn("quota-meter-beta", str(nodes))
        self.assertNotIn("quota-card-alpha", str(nodes))
        self.panel.handle("ui.action", next(n for n in nodes if n.get("payload") == {"runner": ""}))
        self.assertIn("quota-meter-alpha", str(tree("popover")))

        self.panel.handle("ui.slot_state", {"slot": "right_panel", "visible": True})
        nodes = tree("right_panel")
        self.assertEqual(sum(n.get("variant") == "meter" for n in nodes), 6)
        self.panel.handle("ui.action", next(n for n in nodes if n.get("action_id") == "fold_runner"))
        nodes = tree("right_panel")
        self.assertEqual(sum(n.get("variant") == "meter" for n in nodes), 3)
        self.panel.handle("ui.action", dict(action_id="panel_days", payload=dict(value="14")))
        self.assertEqual(next(n["selected"] for n in tree("right_panel") if n.get("key") == "panel_days"), "14")
        self.assertEqual(self.panel.folded, {"alpha"})
        self.panel.handle("ui.slot_state", {"slot": "command_tab", "visible": True})
        nodes = tree("command_tab")
        self.assertEqual(sum(n.get("key", "").startswith("analysis-meter-") for n in nodes), 6)
        self.assertIn("采样不足", str(nodes))
        self.assertIn("runner:alpha", str(next(n for n in nodes if n.get("action_id") == "analysis_session")))

    def test_signal_scope_inclusive_thresholds_and_clearing(self):
        self.panel.handle("app.focus_changed", focus(None, ("alpha",)))
        self.frames()
        for used, expected in [(80, "warning"), (95, "danger"), (70, None)]:
            self.panel.handle("core.account_updated", {"account": dict(
                runner_id="alpha", state="ok", limits=[dict(label="测试", used_percent=used)])})
            badge, = [f["params"] for f in self.frames() if f.get("event") == "ui.set_badge"]
            self.assertEqual((badge["target"], badge["action_id"]), ("header", "usage_summary"))
            self.assertEqual(badge["dot"], bool(expected))
            self.assertEqual(badge.get("tone"), expected)
            if expected:
                self.assertIn(f"{100-used}%", badge["tooltip"])
        self.panel.handle("core.account_updated", {"account": dict(
            runner_id="outside", state="ok", limits=[dict(label="测试", reached=True)])})
        self.assertNotIn("ui.set_badge", str(self.frames()))
        self.panel.handle("app.focus_changed", focus(None, ("outside",)))
        self.assertIn("danger", str(self.frames()))
        self.panel.handle("core.account_updated", {"account": dict(runner_id="outside", state="signed_out")})
        self.assertFalse(next(f["params"]["dot"] for f in self.frames() if f.get("event") == "ui.set_badge"))

    def test_workspace_heat_prioritizes_running_and_paginates_all_sections(self):
        for i in range(6):
            data = session(f"recent{i}", "alpha", 20+i)
            data.update(workspace_id="w1", updated_at_ms=i, title=f"工作项{i}", status="running" if not i else "idle")
            data["usage"].update(last_turn=dict(input_tokens=100, cached_input_tokens=i),
                                 last_turn_metrics=dict(output_tps=i, ttft_ms=30+i))
            self.panel.handle("core.session_updated", {"session": data})
        self.panel.handle("app.focus_changed", dict(focus(), workspace_id="w1"))
        self.panel.handle("ui.slot_state", dict(slot="popover", visible=True))
        self.frames()
        for section in ("context", "cache", "perf"):
            self.panel.handle("ui.action", dict(action_id="set_page", payload=dict(value=section)))
            root = next(f["params"]["root"] for f in self.frames() if f.get("event") == "ui.render")
            nodes = validate_tree(root, self)
            self.assertIn("1/2", str(root["children"][0]))
            links = [n["payload"]["session_id"] for n in nodes if n.get("action_id") == "analysis_session"]
            self.assertEqual(len(links), 4)
            self.assertEqual(links[:2], ["recent0", "s1"])
            self.panel.handle("ui.action", dict(action_id="heat_page", payload=dict(delta=1)))
            root = self.frames()[-1]["params"]["root"]
            self.assertIn("2/2", str(root["children"][0]))
        self.panel.handle("app.focus_changed", focus())
        self.assertIn("当前工作区暂无相关会话采样", str(self.frames()))

    def test_panel_window_deltas_reset_and_sample_age(self):
        now = int(usage.time.time() * 1000)
        account = dict(runner_id="beta", state="ok", plan=dict(id="test", label="Pro"))
        for age, used in [(3, 15), (2, 30), (0, 55)]:
            self.panel.handle("core.account_updated", {"account": dict(
                account, updated_at_ms=now-age*DAY,
                limits=[dict(id="monthly", label="月额度", window_minutes=43200, used_percent=used)])})
        self.panel.handle("app.focus_changed", focus(None, ("beta",)))
        self.panel.handle("ui.slot_state", dict(slot="right_panel", visible=True))
        self.assertIn("85% → 45%（-40 个百分点）", str(self.frames()))
        self.panel.handle("ui.action", dict(action_id="panel_days", payload=dict(value="1")))
        self.assertIn("采样不足", str(self.frames()))
        self.panel.handle("ui.action", dict(action_id="panel_days", payload=dict(value="7")))
        self.frames()
        self.panel.handle("core.account_updated", {"account": dict(
            account, updated_at_ms=now, limits=[dict(id="monthly", label="月额度", window_minutes=43200, used_percent=1)])})
        self.assertIn("已重置 · 不可比", str(self.frames()))

    def test_clear_filters_keeps_analysis_window_and_cache_counts(self):
        self.panel.handle("ui.slot_state", dict(slot="command_tab", visible=True))
        self.frames()
        for key, value in [("days", "14"), ("source", "bot"), ("workspace", "missing"), ("runner", "other")]:
            self.panel.handle("ui.action", dict(action_id="analysis_"+key, payload=dict(value=value)))
        self.assertIn("当前条件下没有用量记录", str(self.frames()[-1]))
        self.panel.handle("ui.action", dict(action_id="analysis_clear"))
        root = self.frames()[-1]["params"]["root"]
        nodes = validate_tree(root, self)
        self.assertEqual(self.panel.analysis.days, 14)
        self.assertIn("runner:alpha", str(nodes))
        rows = next(n["items"] for n in nodes if n["kind"] == "key_value")
        self.assertEqual([r["value"] for r in rows[:2]], ["8k", "2k"])
        bar = next(n for n in nodes if n.get("key") == "analysis-daily-bar")
        self.assertEqual(len(bar["groups"]), 7)
        self.assertEqual(bar["groups"][-1]["series"][0]["value"], 11500)

    def test_refresh_failure_and_recovery_update_active_footer(self):
        self.panel.handle("ui.slot_state", dict(slot="popover", visible=True))
        self.frames()
        self.panel.handle("ui.action", dict(action_id="refresh_accounts"))
        request = next(f for f in self.frames() if f.get("method") == "core.refresh_account")
        self.panel.handle_reply(dict(id=request["id"], ok=False))
        frames = self.frames()
        self.assertIn("额度 刷新失败", str(frames))
        self.assertIn("无法获取套餐额度，请稍后刷新", str(frames))
        self.panel.handle("core.account_updated", dict(account=self.panel.accounts["alpha"]))
        self.assertIn("额度 65%", str(self.frames()))
