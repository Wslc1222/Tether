"""Tether v3 NDJSON。主线程只路由帧，等待宿主响应和 CLI 的工作交给后台线程。"""
import itertools
import json
import sys
import threading
import time

from runner_engine import Job, TaskError, Turn, runner_info
from ui import panel


class RPC:
    def __init__(self):
        self.writer = threading.Lock()
        self.ids = itertools.count(1)
        self.pending = {}

    def write(self, **frame):
        line = json.dumps(frame, ensure_ascii=False, separators=(",", ":"))
        with self.writer:
            print(line, flush=True)

    def call(self, method, params, wait=True):
        key = f"dock-{next(self.ids)}"
        if wait:
            ready = threading.Event()
            response = {}
            self.pending[key] = ready, response
        self.write(id=key, method=method, params=params)
        if not wait:
            return
        ready.wait(10)
        self.pending.pop(key, None)
        if not response.get("ok"):
            raise TaskError(f"宿主未确认 {method}，已中止操作")
        return response.get("result")

    def resolve(self, frame):
        pending = self.pending.get(frame["id"])
        if pending:
            ready, response = pending
            response.update(frame)
            ready.set()


class Plugin:
    def __init__(self):
        self.rpc = RPC()
        self.lock = threading.RLock()
        self.settings = {}
        self.info = runner_info({})
        self.diag = {}
        self.message = ""
        self.workspace_id = None
        self.paths = {}
        self.revision = 0
        self.focus_events = 0
        self.turns = {}
        self.jobs = {}
        self.preparing = False
        self.stopping = False

    @property
    def workspace(self):
        return self.paths.get(self.workspace_id)

    def render(self):
        root = panel(self.info, self.diag, self.workspace, len(self.turns),
                     self.message, self.preparing)
        for slot in ("settings_section", "right_panel"):
            self.rpc.write(event="ui.render", params=dict(slot=slot, root=root))

    def launch(self, job, work):
        def run():
            try:
                work()
            finally:
                with self.lock:
                    del self.jobs[job]

        if not self.stopping:
            thread = threading.Thread(target=run, daemon=True)
            self.jobs[job] = thread
            thread.start()

    def refresh(self):
        self.revision += 1
        revision, workspace = self.revision, self.workspace
        job = Job(self.settings)

        def detect():
            info, diag = job.diagnose(workspace)
            with self.lock:
                if self.stopping or revision != self.revision:
                    return
                changed = any(self.info[k] != info[k] for k in ("available", "detected_models"))
                self.info, self.diag = info, diag
                self.render()
                if changed:
                    self.rpc.call("core.detect_runners", {}, wait=False)

        self.diag = {"detecting": True}
        self.render()
        self.launch(job, detect)

    def initial_focus(self):
        try:
            focus = self.rpc.call("app.get_focus_context", {})
        except TaskError:
            return
        with self.lock:
            if not self.focus_events and self.workspace_id != focus.get("workspace_id"):
                self.workspace_id = focus.get("workspace_id")
                self.refresh()

    def prepare(self):
        mount = self.diag.get("mount")
        if self.preparing or not mount or not self.info["available"]:
            return
        job = Job(self.settings)
        job.path = self.info["binary_path"]
        revision, workspace, target = self.revision, self.workspace, self.workspace_id
        self.preparing = True
        self.message = "正在核对焦点与挂载目录…"
        self.render()

        def work():
            try:
                current = job.mount(workspace)
                focus = self.rpc.call("app.get_focus_context", {})
                with self.lock:
                    if (revision != self.revision or current != mount
                            or focus.get("workspace_id") != target):
                        raise TaskError("焦点或挂载目录已改变，已取消预建")
                job.prepare(workspace)
                notice = "已为当前工作区预建 1 个共享槽位"
            except (TaskError, OSError) as exc:
                notice = str(exc) if isinstance(exc, TaskError) else "预建失败，请检查 CLI 路径"
            with self.lock:
                self.preparing = False
                if self.revision == revision:
                    self.message = notice
                    self.refresh()
                else:
                    self.render()

        self.launch(job, work)

    def start_turn(self, params):
        request = params["request"]
        key = (params["runner_id"], request["session_id"], request["request_id"])
        if key in self.turns:
            return

        def emit(event_type, **fields):
            self.rpc.call("runner.turn_event", dict(
                runner_id=key[0], session_id=key[1], request_id=key[2],
                event=dict(type=event_type, **fields)))

        def warn(message):
            self.rpc.write(event="app.log", params=dict(level="warning", message=message))
            with self.lock:
                self.message = message

        def run():
            try:
                turn.run()
            except TaskError as exc:
                warn(str(exc))
            finally:
                with self.lock:
                    del self.turns[key]
                    if not self.stopping:
                        self.render()

        turn = Turn(self.settings, request, self.cache, emit, warn)
        self.turns[key] = turn
        self.launch(turn, run)
        self.render()

    def handle(self, frame):
        if "ok" in frame:
            self.rpc.resolve(frame)
            return
        if "method" in frame:
            if frame["method"] == "runner.detect":
                self.rpc.write(id=frame["id"], ok=True, result=self.info)
            else:
                self.rpc.write(id=frame["id"], ok=False,
                               error=dict(code="method_not_found", message="不支持此请求"))
            return
        event, p = frame["event"], frame.get("params", {})
        with self.lock:
            if event == "host.init":
                self.cache = p["cache_dir"]
                self.settings = p.get("settings", {})
                self.paths = {w["id"]: w["path"] for w in p["snapshot"].get("workspaces", [])}
                self.refresh()
                self.launch(Job(self.settings), self.initial_focus)
            elif event == "settings.updated":
                self.settings = p["settings"]
                self.refresh()
            elif event == "app.focus_changed":
                self.focus_events += 1
                if self.workspace_id != p.get("workspace_id"):
                    self.workspace_id = p.get("workspace_id")
                    self.message = ""
                    self.refresh()
            elif event == "core.workspace_changed":
                self.paths = {w["id"]: w["path"] for w in p["workspaces"]}
                self.refresh()
            elif event == "ui.action":
                if p["action_id"] == "refresh":
                    self.message = ""
                    self.refresh()
                elif p["action_id"] == "prepare":
                    self.prepare()
            elif event == "runner.run_turn":
                self.start_turn(p)
            elif event == "runner.cancel_turn":
                turn = self.turns.get((p["runner_id"], p["session_id"], p["request_id"]))
                if turn:
                    turn.cancel()

    def shutdown(self):
        deadline = time.monotonic() + 0.18
        with self.lock:
            self.stopping = True
            threads = list(self.jobs.values())
            for job in self.jobs:
                job.cancel()
        for thread in threads:
            thread.join(max(0, deadline - time.monotonic()))


if __name__ == "__main__":
    plugin = Plugin()
    try:
        for line in sys.stdin:
            frame = json.loads(line)
            if frame.get("event") == "host.shutdown":
                break
            plugin.handle(frame)
    finally:
        plugin.shutdown()
