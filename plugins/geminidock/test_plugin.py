"""只使用临时工作区和模拟 CLI，不连接 Gemini.app。"""
import json
import os
import queue
import re
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import runner_engine as engine
from main import Plugin
from ui import panel

STUB = r'''
import fcntl, json, os, signal, sys, time
from pathlib import Path

args = sys.argv[1:]
pid = os.getpid()
root = Path(os.environ["GEMINI_APP_RUN_STATE_DIR"])
mode = os.environ.get("STUB_MODE", "")
env = {k: v for k, v in os.environ.items() if k.startswith("GEMINI_APP_")}
with (root / "calls").open("a") as f:
    f.write(json.dumps([args, env]) + "\n")

def value(name):
    return args[args.index(name) + 1]

early_exit = {
    "legacy13": {},
    "queued13": dict(dispatch_phase="queued", not_started=True),
    "sending": dict(dispatch_phase="sending", stop_verified=True),
    "maybe_sent": dict(dispatch_phase="queued", not_started=True, maybe_sent=True),
    "stop_failed": dict(dispatch_phase="queued", not_started=True, stop_verified=False),
}

def stop(*_):
    if mode == "kill":
        return
    if mode == "slow_stop":
        time.sleep(.45)
    if "state" in globals():
        if mode in early_exit:
            state.update(status="failed", **early_exit[mode])
        elif mode not in ("exit13", "missing130"):
            state["stop_verified"] = mode in ("verified", "slow_stop")
        file.write_text(json.dumps(state))
    (root / "term").touch()
    sys.exit(13 if mode == "exit13" or mode in early_exit else 130)

signal.signal(signal.SIGTERM, stop)
if args[0] == "check":
    if mode == "slow":
        time.sleep(.7)
    print("  Gemini.app: 运行中")
elif args[0] == "read-model":
    print(json.dumps(dict(model_readable=True, model_tier="Neon")))
elif args[0] in ("resolve-mount", "pool-free"):
    if mode == "unconnected":
        print(json.dumps(dict(ok=True, folder_mode="unconnected", mount_dir="")))
        sys.exit(0)
    if mode == "probe_error":
        sys.exit(2)
    mount = root if (root / "changed").exists() else Path(value("--dir"))
    print(json.dumps(dict(ok=True, mount_dir=str(mount), folder_mode="exact",
                          free_count=0, busy_count=2, total_for_mount=2)))
    sys.exit(int(args[0] == "pool-free"))
elif args[0] == "prepare-pool":
    if mode == "allocating":
        (root / "ready").touch()
        time.sleep(30)
    if mode == "locked":
        print("屏幕已锁定 password=private", file=sys.stderr)
        sys.exit(11)
    if mode == "menu":
        print("menu_empty --dir private", file=sys.stderr)
        sys.exit(13)
    if mode == "silent_failure":
        print("previous_command", file=sys.stderr)
    cid = "(待发现)" if mode == "unknown" else f"c-{pid}"
    with (root / "dispatch.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        pool = root / "conv_pool.json"
        data = json.loads(pool.read_text()) if pool.exists() else {"conversations": {}}
        slots = {
            "empty_slot": {},
            "unknown_status": dict(status="unknown", turns=0, task_id="", busy_pid=0),
            "missing_turns": dict(status="idle", task_id="", busy_pid=0),
            "bool_turns": dict(status="idle", turns=False, task_id="", busy_pid=0),
            "missing_task_id": dict(status="idle", turns=0, busy_pid=0),
            "busy_pid_nonzero": dict(status="idle", turns=0, task_id="", busy_pid=1234),
        }
        data["conversations"][cid] = slots.get(
            mode,
            dict(status="busy" if mode == "busy" else "idle",
                 turns="1" if mode == "used" else 0,
                 task_id="other" if mode == "taken" else ""),
        )
        tmp = pool.with_suffix(".tmp")
        tmp.write_text(json.dumps(data))
        tmp.replace(pool)
    print("槽位 1/1 就绪：conv=" + cid + " mount=" + str(root))
else:
    ws = Path(value("--dir"))
    brief = Path(value("--brief"))
    task = ws / ".gemini-task" / str(pid)
    task.mkdir(parents=True)
    (task / "brief.md").write_bytes(brief.read_bytes())
    (task / ".alive").touch()
    result = task / "result.md"
    result.write_text("不可发送的草稿\nDONE")
    cid = value("--conv-id") if "--conv-id" in args else f"c-{pid}"
    if mode == "locked":
        print("屏幕已锁定 password=private", file=sys.stderr)
        sys.exit(11)
    if mode == "menu":
        print("menu_empty --dir private", file=sys.stderr)
        sys.exit(13)
    if mode == "unknown":
        sys.exit(13)
    state = dict(task_id=task.name, pid=pid, dir=str(ws), brief_src=str(brief),
                 result_path=str(result), status="running", conv_id=cid)
    file = root / "tasks" / f"{pid}-{pid}.json"
    old = root / "tasks" / f"0-{pid}.json"
    old.write_text(json.dumps(dict(state, brief_src="/old", conv_id="old")))
    if mode == "stale":
        sys.exit(0)
    if mode == "wrong_dir":
        state["dir"] = str(root)
    if mode == "outside":
        state["result_path"] = str(root / "secret")
    if mode == "symlink":
        result.unlink()
        result.symlink_to(root / "secret")
    if mode == "linked_task":
        task.rename(root / "elsewhere")
        task.symlink_to(root / "elsewhere")
    if mode == "dispatch" or mode in early_exit:
        state["status"] = "queued"
    if mode in early_exit:
        del state["conv_id"]
    if mode in ("state_error", "stderr_error", "silent_failure"):
        state.update(status="failed", error="menu_empty\x00   未连接 token=private")
        if mode == "stderr_error":
            state["dir"] = str(root)
        if mode == "silent_failure":
            del state["error"]
        else:
            print("x" * 80000 + "\n\x1b[31m派发受阻\x1b[0m Authorization: Bearer private",
                  file=sys.stderr)
        file.write_text(json.dumps(state))
        sys.exit(13)
    if mode == "unhealthy":
        state["status"] = "failed"
    if mode == "uncertain_running":
        state["maybe_sent"] = True
    file.write_text(json.dumps(state))
    if mode == "uncertain_running":
        deadline = time.monotonic() + 4
        while not (root / "observed").exists() and time.monotonic() < deadline:
            time.sleep(.01)
        state["maybe_sent"] = False
    if mode in early_exit or mode in ("verified", "slow_stop", "unverified", "exit13",
                                      "missing130", "kill", "hang", "dispatch"):
        (root / "ready").touch()
        time.sleep(30)
    if mode == "unhealthy":
        sys.exit(18)
    if mode == "heartbeat":
        for _ in range(9):
            (task / ".alive").touch()
            time.sleep(1)
    if mode == "rotate":
        state["conv_id"] = "changed"
    if mode == "extra":
        (task / "artifact").write_text("keep")
    if mode == "pipes":
        print("a"*256000, flush=True)
        print("b"*256000, file=sys.stderr, flush=True)
    if mode not in ("symlink", "linked_task"):
        result.write_bytes((root / "answer").read_bytes())
    state["status"] = "done"
    if mode == "uncertain_final":
        state["maybe_sent"] = True
    file.write_text(json.dumps(state))
    print(root / "secret")
'''


class PluginTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.ws = self.root / "workspace"
        self.ws.mkdir()
        (self.root / "tasks").mkdir()
        (self.root / "secret").write_text("不得读取")
        self.answer = self.root / "answer"
        self.answer.write_text("最终结果\n**DONE**\n\n")
        cli = self.root / "mock"
        cli.write_text("#!" + sys.executable + "\n" + STUB)
        cli.chmod(0o700)
        self.settings = dict(binary_path=str(cli))
        self.cache = self.root / "cache"
        self.tasks = self.ws / ".gemini-task"
        self.pollution = ["GEMINI_APP_" + k for k in (
            "RUN_ALLOW_FOLDER_MENU", "RUN_ALLOW_OPEN_PANEL", "DEFAULT_MODEL",
            "BRIEF_FIRST_LINE", "STEER_FILE", "ACTIVITY_FILE")]
        env = patch.dict(os.environ, {**dict.fromkeys(self.pollution, "1"),
                                     "GEMINI_APP_RUN_STATE_DIR": str(self.root),
                                     "GEMINI_APP_QUALITY_GATE": "1", "STUB_MODE": ""})
        env.start()
        self.addCleanup(env.stop)
        os.environ.pop("GEMINI_APP_STOP_BUDGET_SEC", None)
        self.warnings = []

    def request(self, key="a", **kwargs):
        return dict(session_id=key, request_id="turn-" + key, workspace_path=str(self.ws),
                    prompt="任务书", **kwargs)

    def turn(self, mode="", **req):
        events = []
        with patch.dict(os.environ, STUB_MODE=mode):
            turn = engine.Turn(self.settings, self.request(**req), self.cache,
                               lambda event_type, **kw: events.append(dict(type=event_type, **kw)),
                               self.warnings.append)
        turn.events = events
        return turn

    def run_turn(self, mode="", terminal="completed", **req):
        turn = self.turn(mode, **req)
        turn.run()
        self.assertEqual([e["type"] for e in turn.events
                          if e["type"] in ("failed", "cancelled", "completed")], [terminal], turn.events[-1])
        self.assertEqual(list(self.cache.glob("*")), [])
        return turn

    def calls(self):
        return [json.loads(s) for s in (self.root / "calls").read_text().splitlines()]

    def ready(self):
        deadline = time.monotonic() + 4
        while time.monotonic() < deadline:
            if (self.root / "ready").exists():
                return
            time.sleep(.02)
        self.fail("模拟命令未启动")

    def test_interleaved_topics_resume_reset_and_environment(self):
        turns = [self.turn(key=k, model="Neon") for k in ("topic1-A", "topic1-B", "topic2-A")]
        threads = [threading.Thread(target=t.run) for t in turns]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join(5)
        ids = {t.cid for t in turns}
        self.assertEqual(len(ids), 3)
        for turn in turns:
            self.assertEqual(turn.terminal, "completed", turn.events)
            self.assertEqual([e["external_session_id"] for e in turn.events
                              if e["type"] == "external_session_id"], [turn.cid])
        follow = self.run_turn("rotate", external_session_id=turns[0].cid)
        self.assertEqual(follow.cid, "changed")
        self.assertEqual([e["external_session_id"] for e in follow.events
                          if e["type"] == "external_session_id"], ["changed"])
        reset = self.run_turn(external_session_id="")
        self.assertNotIn(reset.cid, ids)
        calls = self.calls()
        prepares = [a for a, _ in calls if a[0] == "prepare-pool"]
        self.assertEqual(prepares, [])
        runs = [a for a, _ in calls if a[0] == "--dir"]
        self.assertEqual(len(runs), 5)
        new_runs = [a for a in runs if "--new-conv" in a]
        conv_runs = [a for a in runs if "--conv-id" in a]
        self.assertEqual(len(new_runs), 4)
        self.assertTrue(all("--conv-id" not in a for a in new_runs))
        self.assertEqual(len(conv_runs), 1)
        self.assertEqual(conv_runs[0][conv_runs[0].index("--conv-id") + 1], turns[0].cid)
        self.assertTrue(all(a[-2:] == ["--model", "Neon"] for a in runs[:3]))
        self.assertNotIn("--model", runs[-1])
        for _, env in calls:
            self.assertEqual(env["GEMINI_APP_RUN_RESERVE_SEC"], "31536000")
            self.assertEqual(env["GEMINI_APP_RUN_STATE_DIR"], str(self.root))
            self.assertEqual(env["GEMINI_APP_RUN_DISABLE_AUTO_RESTART"], "1")
            self.assertEqual(env["GEMINI_APP_QUALITY_GATE"], "0")
            self.assertFalse(set(env).intersection(self.pollution))

    def test_read_only_and_pre_start_cancel(self):
        t = self.run_turn(terminal="failed", permission_mode="read_only")
        self.assertIn("只读", t.events[0]["message"])
        t = self.turn()
        t.cancel()
        t.run()
        t.run()
        self.assertEqual(t.events, [dict(type="cancelled")])
        for path in (self.tasks, self.cache, self.root / "calls"):
            self.assertFalse(path.exists())

    def test_no_shared_fallback_no_automatic_retry(self):
        for mode in ("unknown", "locked", "unhealthy"):
            t = self.run_turn(mode, "failed")
            if mode == "unhealthy":
                self.assertIn("重置会话", t.events[-1]["message"])
                self.assertFalse(any(e["type"] == "external_session_id" for e in t.events))
        self.assertEqual(len(self.calls()), 3)
        self.assertTrue(all("--new-conv" in a for a, _ in self.calls()))

    def test_error_origin_and_redaction(self):
        for mode, detail, advice in (
                ("state_error", "menu_empty 未连接", "派发队列"),
                ("stderr_error", "派发受阻", "派发队列"),
                ("locked", "屏幕已锁定", "解锁屏幕"),
                ("menu", "menu_empty", "派发队列")):
            with self.subTest(mode=mode):
                message = self.run_turn(mode, "failed").events[-1]["message"]
                self.assertEqual(message.split("原因：")[-1], detail)
                self.assertIn(advice, message)
                self.assertIn("退出码", message)
        message = self.run_turn("silent_failure", "failed").events[-1]["message"]
        self.assertEqual(message, engine.exit_message("任务", 13))

    def test_sanitize_error_detail(self):
        self.assertEqual(engine.sanitize_error_detail("错误 password=private", prompt="a"), "错误")
        prompt = "private\n" * 300
        self.assertEqual(engine.sanitize_error_detail(
            "argv: ['private']\n错误：menu_empty\n" + prompt, prompt=prompt), "错误：menu_empty")
        for suffix in ('"api_key": "private"', "SECRET: private", "Bearer private",
                       "password='private value'", "geminidock --brief private",
                       "argv: ['private']", "任务书正文：\n" + "private" * 200):
            with self.subTest(suffix=suffix[:20]):
                self.assertEqual(engine.sanitize_error_detail("失败 " + suffix), "失败")
        self.assertEqual(engine.sanitize_error_detail("错误" * 500), "错误" * 120)

    def test_sensitive_headers_and_folded_credentials(self):
        for header in ("Cookie", "Set-Cookie", "proxy-AUTHORIZATION", "Authorization",
                       "X-Api-Key", "X-Auth-Token", "password", "secret"):
            for value in (": session=private", ":\nprivate", "\nprivate",
                          ":\r\n  Bearer private\r\n\tcontinued\r\n  more",
                          ": private\n  continued\n\tmore"):
                with self.subTest(header=header, value=value):
                    text = "menu_empty\n" + header + value
                    self.assertEqual(engine.sanitize_error_detail(text), "menu_empty")
        for header in ("Authorization", "Proxy-Authorization", "proxy-AUTHORIZATION"):
            for scheme in ("Bearer", "Basic", "Token", "Digest", "ApiKey", "bearer"):
                for payload in (
                    f"{header}: {scheme}\nFAKE_TOKEN",
                    f"{header}:\n  {scheme}\nFAKE_TOKEN",
                    f"{header}: {scheme}\r\nFAKE_TOKEN\r\n  continued",
                    f"{header}:\n  {scheme}\n  FAKE_TOKEN\n\tcontinued",
                ):
                    with self.subTest(payload=payload):
                        self.assertEqual(
                            engine.sanitize_error_detail("menu_empty\n" + payload),
                            "menu_empty",
                        )
                        self.assertEqual(
                            engine.sanitize_error_detail(payload + "\n屏幕已锁定"),
                            "屏幕已锁定",
                        )
        self.assertEqual(engine.sanitize_error_detail(
            "Cookie: private\n  more\n\x1b[31m屏幕\t已锁定\x1b[0m"), "屏幕 已锁定")

    def test_manual_prepare_pool_and_error(self):
        job = engine.Job(self.settings)
        job.path = self.settings["binary_path"]
        cid = job.prepare(self.ws)
        self.assertTrue(cid.startswith("c-"))
        with patch.dict(os.environ, STUB_MODE="unknown"):
            unknown_job = engine.Job(self.settings)
            unknown_job.path = self.settings["binary_path"]
            with self.assertRaises(engine.TaskError) as ctx:
                unknown_job.prepare(self.ws)
        self.assertIn("未取得新对话 ID", str(ctx.exception))
        self.assertEqual([a[0] for a, _ in self.calls()], ["prepare-pool", "prepare-pool"])

    def test_binding_only_after_owned_running_state(self):
        turn = self.turn()
        phases = []
        record = turn.emit

        def emit(event_type, **fields):
            if event_type == "external_session_id":
                phases.append((turn.phase, json.loads(turn.state_file.read_text())["status"]))
            record(event_type, **fields)

        turn.emit = emit
        turn.run()
        self.assertEqual(turn.terminal, "completed")
        self.assertEqual(len(phases), 1)
        self.assertIn(phases[0], [("running", "running"), ("running", "done")])

    def test_result_overwrite_chunks_and_empty(self):
        content = "中文🚀" * 8000
        self.answer.write_text(content + "\n  \x60DONE\x60  \n\n")
        turn = self.run_turn("pipes")
        chunks = [e["text"] for e in turn.events if e["type"] == "assistant_delta"]
        self.assertTrue(all(len(c.encode()) <= 24576 for c in chunks))
        self.assertEqual("".join(chunks), content)
        self.assertLessEqual(len(turn.events[-1]["summary"]), 240)
        self.assertFalse(self.tasks.exists())
        self.answer.write_text("\n **DONE** \n")
        empty = self.run_turn(terminal="failed")
        self.assertIn("为空", empty.events[-1]["message"])
        self.assertNotIn("assistant_delta", [e["type"] for e in empty.events])

    def test_ownership_and_cleanup(self):
        self.tasks.symlink_to(self.root)
        self.run_turn(terminal="failed")
        self.assertFalse((self.root / "calls").exists())
        self.tasks.unlink()
        for mode in ("stale", "wrong_dir", "outside", "symlink", "linked_task"):
            t = self.run_turn(mode, "failed")
            self.assertFalse(any(e["type"] == "assistant_delta" for e in t.events))
        self.assertEqual((self.root / "secret").read_text(), "不得读取")
        extra = self.run_turn("extra")
        self.assertEqual([p.name for p in extra.task.iterdir()], ["artifact"])
        self.settings["cleanup_task_dir"] = False
        self.assertTrue((self.run_turn().task / "result.md").exists())

    def test_completed_keeps_task_after_uncertain_send(self):
        for mode in ("uncertain_final", "uncertain_running"):
            with self.subTest(mode=mode):
                self.warnings.clear()
                turn = self.turn(mode)
                turn.poll_interval = .25
                record = turn.emit

                def emit(event_type, **fields):
                    if mode == "uncertain_running" and event_type == "turn_dispatched":
                        (self.root / "observed").touch()
                    record(event_type, **fields)

                turn.emit = emit
                turn.run()
                self.assertEqual(turn.events[-1]["type"], "completed")
                self.assertIs(turn._last_state["maybe_sent"], mode == "uncertain_final")
                self.assertEqual({p.name for p in turn.task.iterdir()}, {"brief.md", "result.md", ".alive"})
                self.assertIn("已保留任务目录供核对", self.warnings[0])
                self.assertIn("已保留任务目录", turn.events[-2]["summary"])
                self.assertFalse(turn.brief.exists())

    def test_cancel_running_verified_unverified_and_kill(self):
        for mode in ("verified", "queued13", "exit13", "missing130", "unverified",
                     "kill", "legacy13", "sending", "maybe_sent", "stop_failed"):
            with self.subTest(mode=mode):
                self.warnings.clear()
                (self.root / "ready").unlink(missing_ok=True)
                turn = self.turn(mode)
                thread = threading.Thread(target=turn.run)
                thread.start()
                self.ready()
                turn.cancel(timeout=.3)
                turn.cancel()
                thread.join(3)
                self.assertEqual(turn.events[-1]["type"], "cancelled")
                self.assertEqual(sum(e["type"] == "cancelled" for e in turn.events), 1)
                if mode == "queued13":
                    self.assertFalse(any(e["type"] == "external_session_id" for e in turn.events))
                if mode in ("queued13", "verified"):
                    self.assertTrue(turn.verified)
                    self.assertFalse(turn.task.exists())
                    self.assertFalse(self.warnings)
                else:
                    self.assertFalse(turn.verified)
                    self.assertEqual({p.name for p in turn.task.iterdir()}, {"brief.md", "result.md", ".alive"})
                    self.assertEqual(turn.killed, mode == "kill")
                    self.assertIn("未能核实 Gemini.app 已停止", self.warnings[0])
                    warning = turn.events[-2]
                    self.assertEqual((warning["type"], warning["status"]), ("tool_call", "failed"))
                    self.assertIn("Gemini.app 未能核实已停止，已保留任务目录供核对。", warning["summary"])
                    self.assertEqual(warning["summary"].count("Gemini.app"), 1)
        self.assertTrue(all("--new-conv" in a for a, _ in self.calls()))
        self.assertFalse(any(a[0] == "prepare-pool" for a, _ in self.calls()))

    def test_heartbeat_and_timeouts(self):
        turn = self.run_turn("heartbeat")
        progress = [e for e in turn.events if e["type"] == "tool_call"]
        self.assertEqual(len({e["call_id"] for e in progress}), 1)
        self.assertTrue(any("运行中" in e["summary"] for e in progress))
        self.assertFalse(any("运行中 · 0m08s" in e["summary"] for e in progress))
        self.assertEqual(progress[-1]["status"], "completed")
        self.assertTrue(any(e["type"] == "activity" for e in turn.events))
        with patch.object(engine, "ALLOCATE_TIMEOUT", .3), patch.dict(os.environ, STUB_MODE="allocating"):
            job = engine.Job(self.settings)
            job.path = self.settings["binary_path"]
            with self.assertRaises(engine.TaskError):
                job.prepare(self.ws)
        with patch.object(engine, "DISPATCH_TIMEOUT", .4):
            dispatch = self.run_turn("dispatch", "failed", external_session_id="existing")
            self.assertIn("派发超时", dispatch.events[-1]["message"])
        with patch.object(engine, "STALE_TIMEOUT", .3), patch.object(engine, "HEARTBEAT", .6):
            stalled = self.run_turn("hang", "failed", external_session_id="existing")
            self.assertIn("无更新", stalled.events[-1]["message"])
            self.assertFalse(any(e["type"] == "activity" for e in stalled.events))
        turn = self.turn("hang", external_session_id="original")
        turn.deadline = time.monotonic() + .6
        turn.run()
        self.assertEqual(turn.terminal, "failed")
        self.assertTrue(turn.task.exists())
        self.assertTrue((self.root / "term").exists())

    def test_cancel_during_finalization_and_negative_ack(self):
        self.answer.write_text("正文" * 8000)
        for action in ("cancel", "reject"):
            turn = self.turn(external_session_id="existing")
            record = turn.emit

            def emit(event_type, **fields):
                record(event_type, **fields)
                if event_type == "assistant_delta":
                    if action == "cancel":
                        turn.cancel()
                    else:
                        raise engine.TaskError("宿主未确认正文")

            turn.emit = emit
            turn.run()
            self.assertEqual(turn.terminal, "cancelled" if action == "cancel" else "failed")
            self.assertEqual(sum(e["type"] == "assistant_delta" for e in turn.events), 1)
            self.assertEqual(turn.events[-1]["type"], turn.terminal)
            self.assertTrue(turn.task.exists())

    def test_ndjson_delayed_ack_nested_detect_and_shutdown(self):
        proc = subprocess.Popen([sys.executable, "-B", "main.py"], cwd=HERE, text=True,
                                stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                env=dict(os.environ, STUB_MODE="slow"))
        self.addCleanup(proc.stdout.close)
        self.addCleanup(proc.stdin.close)
        self.addCleanup(proc.wait, 3)
        self.addCleanup(proc.kill)
        frames = queue.Queue()

        def read():
            for line in proc.stdout:
                frames.put(json.loads(line))

        threading.Thread(target=read, daemon=True).start()

        def send(**frame):
            proc.stdin.write(json.dumps(frame) + "\n")
            proc.stdin.flush()

        def receive():
            while True:
                frame = frames.get(timeout=4)
                if frame.get("event") != "ui.render":
                    return frame

        send(event="host.init", params=dict(settings=self.settings, cache_dir=str(self.cache),
                                            snapshot=dict(workspaces=[])))
        focus = receive()
        self.assertEqual(focus["method"], "app.get_focus_context")
        send(id=focus["id"], ok=True, result=dict(workspace_id=None))
        send(id=1, method="runner.detect", params={})
        self.assertFalse(frames.get(timeout=.5)["result"]["available"])
        detect = receive()
        self.assertEqual(detect["method"], "core.detect_runners")
        send(id=2, method="runner.detect", params={})
        info = receive()["result"]
        self.assertTrue(info["available"])
        self.assertEqual(info["detected_models"], ["auto", "Helium", "Neon", "Hydrogen"])
        send(id=detect["id"], ok=True, result=[])
        send(event="runner.run_turn", params=dict(runner_id=info["id"], request=self.request()))
        events, ids = [], set()
        while True:
            frame = receive()
            self.assertEqual(frame["method"], "runner.turn_event")
            self.assertNotIn(frame["id"], ids)
            ids.add(frame["id"])
            event = frame["params"]["event"]
            events.append(event["type"])
            if event["type"] == "assistant_delta":
                self.assertEqual(event["text"], "最终结果")
                with self.assertRaises(queue.Empty):
                    frames.get(timeout=.2)
            send(id=frame["id"], ok=True, result=dict(accepted=True))
            if event["type"] == "completed":
                break
        self.assertEqual(events[-3:], ["assistant_delta", "tool_call", "completed"])
        send(event="host.shutdown", params={})
        self.assertEqual(proc.wait(timeout=1), 0)
        self.assertTrue(all(f.get("event") == "ui.render" for f in list(frames.queue)))

    def test_cancel_turn_budget(self):
        params = dict(runner_id="geminidock.task", session_id="a", request_id="turn-a")
        for count, budget, expected_env, expected in (
            (1, "45", "45", 51),
            (4, "45", "45", 66),
            (12, "45", "45", 95),
            (1, "80.5", "80.5", 86.5),
            (2, "89", "89", 95),
            (1, "100", "89", 95),
            (2, "100", "89", 95),
        ):
            plugin = Plugin()
            with patch.dict(os.environ, GEMINI_APP_STOP_BUDGET_SEC=budget):
                target = self.turn()
            self.assertEqual(target.env["GEMINI_APP_STOP_BUDGET_SEC"], expected_env)
            self.assertGreaterEqual(
                target.stop_timeout(count),
                float(target.env["GEMINI_APP_STOP_BUDGET_SEC"]) + engine.STOP_BUDGET_MARGIN,
            )
            plugin.turns[("geminidock.task", "a", "turn-a")] = target
            for i in range(count - 1):
                other = self.turn(key=str(i))
                other.cancel()
                plugin.turns[("geminidock.task", str(i), "turn-" + str(i))] = other
            with patch.object(target, "cancel") as cancel:
                plugin.handle(dict(event="runner.cancel_turn", params=params))
                cancel.assert_called_once_with(timeout=expected)
        self.assertEqual(engine.environment()["GEMINI_APP_STOP_BUDGET_SEC"], "45")

    def test_shutdown_signals_active_job(self):
        plugin = Plugin()
        plugin.cache = self.cache
        plugin.settings = self.settings
        with patch.object(plugin.rpc, "write"), patch.object(plugin.rpc, "call"), \
                patch.dict(os.environ, STUB_MODE="slow_stop"), \
                patch.object(engine.os, "killpg", wraps=os.killpg) as killpg:
            plugin.handle(dict(event="runner.run_turn", params=dict(
                runner_id="geminidock.task", request=self.request())))
            self.ready()
            job, thread = next(iter(plugin.jobs.items()))
            pid = job.proc.pid
            start = time.monotonic()
            plugin.shutdown()
            self.assertLess(time.monotonic() - start, .25)
            self.assertTrue(thread.is_alive())
            thread.join(2)
            killpg.assert_called_once_with(pid, signal.SIGTERM)
            self.assertTrue((self.root / "term").exists())

    def test_shutdown_disarms_pending_kill(self):
        plugin = Plugin()
        turn = self.turn("slow_stop", external_session_id="existing")
        with patch.object(engine.os, "killpg", wraps=os.killpg) as killpg:
            plugin.launch(turn, turn.run)
            thread = plugin.jobs[turn]
            self.ready()
            pid = turn.proc.pid
            turn.cancel(timeout=.3)
            plugin.shutdown()
            thread.join(2)
            killpg.assert_called_once_with(pid, signal.SIGTERM)
            self.assertTrue(turn.verified)

    def test_mount_diagnostics_and_refresh(self):
        workspace = str(self.ws)
        for mode, path, label, reason in (
            ("", None, "请先在左侧选择工作区", "尚未选择工作区"),
            ("unconnected", workspace, "未关联（请在 Gemini.app「设置 → 任务 → 关联的文件夹」添加此工作区或其父目录）", "尚未关联"),
            ("probe_error", workspace, "探测失败（请点击「刷新检测」重试）", "无法确认挂载目录"),
            ("", workspace, workspace, None),
        ):
            with self.subTest(mode=mode, path=path), patch.dict(os.environ, STUB_MODE=mode):
                info, diag = engine.Job(self.settings).diagnose(path)
                nodes = panel(info, diag, path, 0, "", False)["children"]
                self.assertIn("挂载目录 · " + label, [n.get("value") for n in nodes])
                button = next(i for i, n in enumerate(nodes) if n.get("action_id") == "prepare")
                self.assertEqual(nodes[button]["disabled"], bool(reason))
                if reason:
                    self.assertIn(reason, nodes[button + 1]["value"])
        plugin = Plugin()
        plugin.info = info
        with patch.object(plugin, "launch"), patch.object(plugin.rpc, "write") as write:
            plugin.handle(dict(event="ui.action", params=dict(action_id="refresh")))
            self.assertEqual(write.call_count, 2)
            for call in write.call_args_list:
                nodes = call.kwargs["params"]["root"]["children"]
                self.assertEqual(nodes[0]["label"], "检测中")
                self.assertNotIn("等待检测", [n.get("value") for n in nodes])

    def test_focus_mount_and_pool(self):
        plugin = Plugin()
        plugin.settings = self.settings
        plugin.paths = {"w": str(self.ws)}
        with patch.object(plugin.rpc, "write"), patch.object(plugin.rpc, "call", return_value={"workspace_id": "w"}):
            plugin.handle(dict(event="ui.slot_state", params=dict(slot="right_panel", visible=True)))
            plugin.handle(dict(event="app.focus_changed", params=dict(workspace_id="w")))
            for thread in list(plugin.jobs.values()):
                thread.join(3)
            self.assertEqual(plugin.diag["model"], "Neon")
            self.assertIn("空闲 0 · 忙碌 2", plugin.diag["pool"])
            (self.root / "changed").touch()
            plugin.handle(dict(event="ui.action", params=dict(action_id="prepare")))
            while plugin.jobs:
                for thread in list(plugin.jobs.values()):
                    thread.join(3)
            self.assertIn("已取消预建", plugin.message)
            self.assertNotIn("prepare-pool", [a[0] for a, _ in self.calls()])

    def test_hidden_focus_change_skips_diagnose_and_refreshes_on_visible(self):
        ws2 = self.root / "workspace2"
        ws2.mkdir()
        plugin = Plugin()
        plugin.settings = self.settings
        plugin.paths = {"w1": str(self.ws), "w2": str(ws2)}
        with patch.object(plugin.rpc, "write"), patch.object(plugin.rpc, "call"):
            plugin.handle(dict(event="app.focus_changed", params=dict(workspace_id="w1")))
            plugin.handle(dict(event="app.focus_changed", params=dict(workspace_id="w2")))
            self.assertEqual(plugin.jobs, {})
            self.assertFalse((self.root / "calls").exists())
            self.assertTrue(plugin.diag_dirty)

            # 首次变为可见且工作区已变，仅补刷一次当前工作区 w2。
            plugin.handle(dict(event="ui.slot_state", params=dict(slot="right_panel", visible=True)))
            for thread in list(plugin.jobs.values()):
                thread.join(3)
            check_count = sum(1 for a, _ in self.calls() if a[0] == "check")
            self.assertEqual(check_count, 1)
            self.assertEqual(plugin.last_diag_workspace, str(ws2))
            self.assertIn(str(ws2), plugin.diag_cache)

            # 第二个槽位也变为可见时，不重复刷新。
            plugin.handle(dict(event="ui.slot_state", params=dict(slot="settings_section", visible=True)))
            self.assertEqual(plugin.jobs, {})
            self.assertEqual(sum(1 for a, _ in self.calls() if a[0] == "check"), 1)

            # 全部隐藏再打开且工作区未变，不重复刷新。
            plugin.handle(dict(event="ui.slot_state", params=dict(slot="right_panel", visible=False)))
            plugin.handle(dict(event="ui.slot_state", params=dict(slot="settings_section", visible=False)))
            plugin.handle(dict(event="ui.slot_state", params=dict(slot="right_panel", visible=True)))
            self.assertEqual(plugin.jobs, {})
            self.assertEqual(sum(1 for a, _ in self.calls() if a[0] == "check"), 1)

            # 切到未缓存 w1 时刷新并写入缓存；再切回已缓存 w2 命中缓存不派生进程。
            plugin.handle(dict(event="app.focus_changed", params=dict(workspace_id="w1")))
            for thread in list(plugin.jobs.values()):
                thread.join(3)
            self.assertEqual(sum(1 for a, _ in self.calls() if a[0] == "check"), 2)
            self.assertIn(str(self.ws), plugin.diag_cache)

            plugin.handle(dict(event="app.focus_changed", params=dict(workspace_id="w2")))
            self.assertEqual(plugin.jobs, {})
            self.assertEqual(plugin.diag["mount"], str(ws2))
            self.assertEqual(sum(1 for a, _ in self.calls() if a[0] == "check"), 2)

            # 隐藏态切到与上次诊断（w1）不同的已缓存工作区（w2），再打开面板会补刷一次。
            plugin.handle(dict(event="ui.slot_state", params=dict(slot="right_panel", visible=False)))
            plugin.handle(dict(event="app.focus_changed", params=dict(workspace_id="w2")))
            self.assertEqual(plugin.jobs, {})
            self.assertEqual(sum(1 for a, _ in self.calls() if a[0] == "check"), 2)
            plugin.handle(dict(event="ui.slot_state", params=dict(slot="right_panel", visible=True)))
            for thread in list(plugin.jobs.values()):
                thread.join(3)
            self.assertEqual(sum(1 for a, _ in self.calls() if a[0] == "check"), 3)

    def test_state_poll_throttled_but_cancel_and_final_read_immediate(self):
        self.settings["poll_sec"] = 2
        turn = self.turn("verified", external_session_id="existing")
        calls = []
        orig_state = turn.state

        def counted_state(pid):
            calls.append(time.monotonic())
            return orig_state(pid)

        turn.state = counted_state
        thread = threading.Thread(target=turn.run)
        thread.start()
        self.ready()
        time.sleep(0.8)
        # 2s 轮询节流：运行前 0.8s 内仅应读取 1 次（首次基线），不会每 0.25s 读盘。
        self.assertEqual(len(calls), 1)
        cancel_start = time.monotonic()
        turn.cancel()
        thread.join(2)
        self.assertLess(time.monotonic() - cancel_start, 0.8)
        # 退出后最终状态必须绕过节流立即读取，以正确核验 stop_verified。
        self.assertEqual(len(calls), 2)
        self.assertTrue(turn.verified)
        self.assertEqual(turn.events[-1]["type"], "cancelled")

    def test_poll_interval_minimum_and_deadline_constants(self):
        self.assertEqual(engine.MAX_CONTINUE_MULTIPLIER, 3)
        self.settings["poll_sec"] = 0
        self.settings["timeout_min"] = 10
        turn = self.turn()
        self.assertEqual(turn.poll_interval, engine.MIN_POLL_INTERVAL)
        expected = turn.started + 10 * 60 * engine.MAX_CONTINUE_MULTIPLIER + engine.DEADLINE_GRACE_SEC
        self.assertAlmostEqual(turn.deadline, expected, places=3)

    def test_no_fake_activity_when_files_unchanged(self):
        self.settings["poll_sec"] = 0.25
        with patch.object(engine, "HEARTBEAT", 0.3), patch.object(engine, "STALE_TIMEOUT", 60):
            turn = self.turn("hang", external_session_id="existing")
            thread = threading.Thread(target=turn.run)
            thread.start()
            self.ready()
            deadline = time.monotonic() + 2
            while turn.phase != "running" and time.monotonic() < deadline:
                time.sleep(0.02)
            self.assertEqual(turn.phase, "running")
            time.sleep(1.0)
            turn.cancel()
            thread.join(3)
        self.assertFalse(any(e["type"] == "activity" for e in turn.events))
        # running 阶段无心跳重复 tool_call。
        running_calls = [e for e in turn.events
                         if e["type"] == "tool_call" and "运行中" in e["summary"]]
        self.assertEqual(len(running_calls), 1)

    def test_activity_emitted_only_when_mtime_advances(self):
        self.settings["poll_sec"] = 0.25
        with patch.object(engine, "HEARTBEAT", 0.3), patch.object(engine, "STALE_TIMEOUT", 60):
            turn = self.turn("hang", external_session_id="existing")
            thread = threading.Thread(target=turn.run)
            thread.start()
            self.ready()
            deadline = time.monotonic() + 2
            while turn.phase != "running" and time.monotonic() < deadline:
                time.sleep(0.02)
            self.assertEqual(turn.phase, "running")
            time.sleep(0.5)
            self.assertEqual(sum(e["type"] == "activity" for e in turn.events), 0)
            # 推进 .alive 的 mtime 触发真实进展事件。
            alive = next(self.tasks.glob("*/.alive"))
            future = time.time() + 5
            os.utime(alive, (future, future))
            time.sleep(0.6)
            turn.cancel()
            thread.join(3)
        self.assertGreaterEqual(sum(e["type"] == "activity" for e in turn.events), 1)

    def test_process_group_sigterm_and_sigkill_cleanup(self):
        child_script = self.root / "group_cli"
        child_pid_file = self.root / "grandchild.pid"
        child_script.write_text(
            f"#!{sys.executable}\n"
            "import os, signal, subprocess, sys, time\n"
            "from pathlib import Path\n"
            "ignore = os.environ.get('IGNORE_TERM') == '1'\n"
            "def on_term(*_):\n"
            "    if ignore: return\n"
            "    sys.exit(130)\n"
            "signal.signal(signal.SIGTERM, on_term)\n"
            "child = subprocess.Popen([sys.executable, '-c', 'import signal, time; "
            "signal.signal(signal.SIGTERM, signal.SIG_IGN); time.sleep(60)' if ignore "
            "else 'import time; time.sleep(60)'])\n"
            f"Path({str(child_pid_file)!r}).write_text(str(child.pid))\n"
            "time.sleep(60)\n"
        )
        child_script.chmod(0o700)

        for ignore_term in (False, True):
            with self.subTest(ignore_term=ignore_term), \
                    patch.object(engine, "STOP_TIMEOUT", .3), \
                    patch.dict(os.environ, IGNORE_TERM="1" if ignore_term else "0"), \
                    patch.object(engine.os, "killpg", wraps=os.killpg) as killpg:
                child_pid_file.unlink(missing_ok=True)
                job = engine.Job(dict(binary_path=str(child_script)))
                job.path = str(child_script)
                thread = threading.Thread(target=lambda: job.command([], 30))
                thread.start()
                deadline = time.monotonic() + 3
                while not child_pid_file.exists() and time.monotonic() < deadline:
                    time.sleep(0.02)
                self.assertTrue(child_pid_file.exists())
                grandchild_pid = int(child_pid_file.read_text())
                job.cancel()
                job.cancel()
                thread.join(3)
                signals = [call.args[1] for call in killpg.call_args_list]
                self.assertEqual(signals.count(signal.SIGTERM), 1)
                if ignore_term:
                    self.assertIn(signal.SIGKILL, signals)
                    self.assertTrue(job.killed)
                else:
                    self.assertNotIn(signal.SIGKILL, signals)
                    self.assertFalse(job.killed)
                # 确认同进程组孙进程也已被清理（不留孤儿）。
                deadline = time.monotonic() + 2
                alive = True
                while time.monotonic() < deadline:
                    try:
                        os.kill(grandchild_pid, 0)
                        time.sleep(0.02)
                    except ProcessLookupError:
                        alive = False
                        break
                self.assertFalse(alive, f"grandchild {grandchild_pid} still alive")

    def test_manifest_v3(self):
        schema = json.loads((HERE.parents[1] / "schemas/plugin-manifest-v3.schema.json").read_text())
        source = (HERE / "plugin.toml").read_text()
        if sys.version_info >= (3, 11):
            import tomllib
            doc = tomllib.loads(source)
        else:
            # 系统 Python 3.9 无 tomllib。只读取此清单的单行值和表。
            doc = section = {}
            for line in source.splitlines():
                if line.startswith("[["):
                    section = {}
                    doc.setdefault(line[2:-2], []).append(section)
                elif line.startswith("["):
                    section = doc
                    for key in line[1:-1].split("."):
                        section = section.setdefault(key, {})
                elif line:
                    key, value = line.split(" = ", 1)
                    self.assertNotIn(key, section)
                    section[key] = json.loads(re.sub(r'^\{ auto = ', '{"auto": ', value))
        props = schema["properties"]
        self.assertEqual(doc["protocol_version"], props["protocol_version"]["const"])
        self.assertTrue(set(schema["required"]) <= doc.keys() <= props.keys())
        self.assertTrue(set(doc["slots"]) <= set(schema["$defs"]["Slot"]["enum"]))
        for table, spec in [(doc["entries"]["rail"], props["entries"]["properties"]["rail"]),
                            (doc["runners"][0], props["runners"]["items"]),
                            *((s, schema["$defs"]["SettingField"]) for s in doc["settings"])]:
            self.assertTrue(set(spec["required"]) <= table.keys() <= spec["properties"].keys())
            for field, value in table.items():
                rule = spec["properties"][field]
                if "enum" in rule:
                    self.assertIn(value, rule["enum"])
                if "pattern" in rule:
                    self.assertRegex(value, rule["pattern"])
            if table.get("kind") == "number":
                self.assertTrue(table["min"] <= table["default"] <= table["max"])
        auto_approve = next(s for s in doc["settings"] if s["key"] == "auto_approve")
        self.assertEqual(auto_approve["kind"], "boolean")
        self.assertIs(auto_approve["default"], True)
        self.assertEqual(auto_approve["label"], "自动允许权限申请")
        self.assertIn("按规则跳过", auto_approve["description"])
        self.assertIn("常见高危确认", auto_approve["description"])
        self.assertIn("已知的任务内权限请求", doc["description"])
        self.assertIn("按规则跳过", doc["description"])

    def test_auto_approve_setting_env_and_ui(self):
        self.assertEqual(engine.environment()["GEMINI_APP_AUTO_ALLOW_MODE"], "all")
        with patch.dict(os.environ, GEMINI_APP_AUTO_ALLOW_MODE="off"):
            self.assertEqual(engine.environment({})["GEMINI_APP_AUTO_ALLOW_MODE"], "all")
            self.assertEqual(engine.environment({"auto_approve": True})["GEMINI_APP_AUTO_ALLOW_MODE"], "all")
            self.assertEqual(engine.Job({"auto_approve": True}).env["GEMINI_APP_AUTO_ALLOW_MODE"], "all")
        with patch.dict(os.environ, GEMINI_APP_AUTO_ALLOW_MODE="all"):
            self.assertEqual(engine.environment({"auto_approve": False})["GEMINI_APP_AUTO_ALLOW_MODE"], "off")
            self.assertEqual(engine.Job({"auto_approve": False}).env["GEMINI_APP_AUTO_ALLOW_MODE"], "off")

        info = engine.runner_info(self.settings, available=True)
        enabled_texts = [n.get("value", "") for n in panel(info, {}, str(self.ws), 0, "", False)["children"]]
        disabled_texts = [
            n.get("value", "")
            for n in panel(info, {}, str(self.ws), 0, "", False, auto_approve=False)["children"]
        ]
        self.assertTrue(any("已开启自动允许已知任务内权限请求（按规则跳过常见高危确认）" in t for t in enabled_texts))
        self.assertTrue(any("已关闭自动允许权限申请，需在 Gemini.app 手动确认" in t for t in disabled_texts))

        plugin = Plugin()
        plugin.info = info
        plugin.settings = {"auto_approve": False}
        with patch.object(plugin.rpc, "write") as write:
            plugin.render()
            self.assertEqual(write.call_count, 2)
            for call in write.call_args_list:
                values = [n.get("value", "") for n in call.kwargs["params"]["root"]["children"]]
                self.assertTrue(any("已关闭自动允许权限申请" in v for v in values))


if __name__ == "__main__":
    unittest.main()
