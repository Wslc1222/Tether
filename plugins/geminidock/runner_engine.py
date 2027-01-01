"""GeminiDock 命令边界和独立轮次。"""
import json
import os
import re
import shutil
import signal
import stat
import subprocess
import tempfile
import threading
import time
from contextlib import suppress
from pathlib import Path

HEARTBEAT = 8
MIN_POLL_INTERVAL = 0.25
ALLOCATE_TIMEOUT = 120
DISPATCH_TIMEOUT = 480
CLI_STOP_BUDGET = 45
STOP_GRACE = 6
STOP_BUDGET_MARGIN = STOP_GRACE
MAX_STOP_TIMEOUT = 95
MAX_CLI_STOP_BUDGET = MAX_STOP_TIMEOUT - STOP_BUDGET_MARGIN
STOP_TIMEOUT = CLI_STOP_BUDGET + STOP_GRACE
STALE_TIMEOUT = 600
# 多轮续跑外层安全上限：单轮 timeout_min（× 60s）乘以最大续跑倍数，再加收尾缓冲。
MAX_CONTINUE_MULTIPLIER = 3
DEADLINE_GRACE_SEC = 120
ERRORS = {
    2: "请检查工作区、任务书和命令参数",
    11: "请解锁屏幕后重试",
    13: "请检查挂载目录、派发队列和 Gemini.app 状态后重试",
    14: "请检查 Gemini.app 和辅助功能权限",
    16: "已用尽续跑次数，请检查任务目录",
    17: "请在 Gemini.app 处理待确认事项后重试",
    18: "原 Gemini.app 会话不可用，请重试或重置会话后重新委派",
    19: "Gemini.app 对话丢失，请检查应用或重置会话",
    124: "任务超时，请检查工作进度或增加超时分钟数",
    130: "任务被中断，请检查 Gemini.app",
}


class TaskError(Exception):
    pass


def sanitize_error_detail(text, max_len=240, *, prompt=None):
    if not isinstance(text, str):
        return ""
    # 先排除整段回显。短指令可能只是凭据字段里的一个字母，不能直接替换。
    if prompt and ("\n" in prompt.strip() or len(prompt.strip()) > max_len):
        text = text.replace(prompt.strip(), "")
    text = re.sub(r"\x1b\[[0-?]*[ -/]*[@-~]", "", text)
    # Authorization/Proxy-Authorization 头或其下一行仅含认证 scheme 时，继续擦除下一行凭据值及缩进续行。
    text = re.sub(
        r"""(?im)\b(?:proxy-)?authorization["']?[ \t]*[:=：][ \t]*"""
        r"""(?:\r?\n[ \t]*)*(?:bearer|basic|token|digest|apikey|api[_-]?key|negotiate|ntlm)[ \t]*"""
        r"""(?:\r?\n[ \t]*)+[^\r\n]*(?:\r?\n[ \t]+[^\r\n]*)*""",
        "", text)
    # 在按行选取摘要前移除凭据。空头的下一行即使没有缩进也可能是值。
    text = re.sub(
        r"""(?im)\b(?:(?:set-)?cookie|(?:proxy-)?authorization|x-api-key|x-auth-token|"""
        r"""token|api[_-]?key|password|secret|bearer)["']?[ \t]*(?:[:=：]|(?=\r?$))"""
        r"""[ \t]*(?:\r?\n[ \t]*)*[^\r\n]*(?:\r?\n[ \t]+[^\r\n]*)*""",
        "", text)
    text = re.split(
        r"""(?i)(?:\b(?:prompt|brief)\b|任务书(?:正文)?)["']?\s*[:=：]""",
        text, maxsplit=1)[0]
    for line in reversed(text.splitlines()):
        line = " ".join(re.sub(r"[\x00-\x1f\x7f-\x9f]", " ", line).split())
        # 丢弃参数及凭据之后的内容，避免带空格的值或认证头被部分展示。
        line = re.split(
            r"""(?i)(?:\b(?:argv|command|cmd)\b|命令行)["']?\s*[:=：]"""
            r"""|(?:^|[\s'"])(?:--[\w-]+|(?:\S*/)?(?:geminidock|gemini-app-run)\s+-)"""
            r"""|(?:token|api[_-]?key|password|secret|authorization|bearer)["']?(?:\s|[:=：])""",
            line, maxsplit=1)[0].rstrip(" \"'\x60,{[")
        if line:
            return line[:max_len]
    return ""


def exit_message(stage, code, *details, prompt=None):
    message = f"{stage}失败（退出码 {code}），{ERRORS.get(code, '请检查 GeminiDock 和 Gemini.app 状态')}"
    for text in details:
        detail = sanitize_error_detail(text, prompt=prompt)
        if detail:
            return f"{message}。原因：{detail}"
    return message


def binary(settings):
    custom = settings.get("binary_path", "").strip()
    if custom:
        return os.path.abspath(os.path.expanduser(custom))
    for candidate in ("~/.local/bin/geminidock", "geminidock", "gemini-app-run",
                      "~/.local/share/geminidock/gemini-app-run"):
        found = shutil.which(os.path.expanduser(candidate))
        if found:
            return found
    return None


def runner_info(settings, path=None, available=False):
    models = settings.get("models", "auto,Helium,Neon,Hydrogen").split(",")
    return dict(id="geminidock.task", display_name="Gemini Task", binary_path=path,
                available=available, default_model="auto", supports_images=False,
                supports_steer=False, thinking_levels=[], model_thinking_levels={},
                detected_models=list(dict.fromkeys(["auto"] + [m.strip() for m in models if m.strip()])),
                model_display_names={"auto": "跟随当前模型"})


def environment(settings=None):
    env = os.environ.copy()
    for name in ("RUN_ALLOW_FOLDER_MENU", "RUN_ALLOW_OPEN_PANEL", "DEFAULT_MODEL",
                 "BRIEF_FIRST_LINE", "STEER_FILE", "ACTIVITY_FILE"):
        env.pop("GEMINI_APP_" + name, None)
    auto_approve = True if settings is None else bool(settings.get("auto_approve", True))
    env.update(GEMINI_APP_QUALITY_GATE="0", GEMINI_APP_RUN_DISABLE_AUTO_RESTART="1",
               GEMINI_APP_RUN_RESERVE_SEC="31536000",
               GEMINI_APP_AUTO_ALLOW_MODE="all" if auto_approve else "off")
    raw_budget = env.get("GEMINI_APP_STOP_BUDGET_SEC")
    if raw_budget is None:
        env["GEMINI_APP_STOP_BUDGET_SEC"] = str(CLI_STOP_BUDGET)
    else:
        try:
            budget = float(raw_budget)
        except ValueError:
            env["GEMINI_APP_STOP_BUDGET_SEC"] = str(CLI_STOP_BUDGET)
        else:
            if budget != budget:  # NaN
                env["GEMINI_APP_STOP_BUDGET_SEC"] = str(CLI_STOP_BUDGET)
            elif budget > MAX_CLI_STOP_BUDGET:
                env["GEMINI_APP_STOP_BUDGET_SEC"] = str(MAX_CLI_STOP_BUDGET)
    return env


def drain(stream, output):
    with stream:
        for block in iter(lambda: stream.read(65536), b""):
            output.extend(block)
            del output[:-65536]


class Job:
    """同一作业串行运行命令。取消线程负责发信号，工作线程负责回收。"""
    def __init__(self, settings):
        self.settings = settings
        self.env = environment(settings)
        self.lock = threading.Lock()
        self.cancelled = False
        self.stop_deadline = None
        self.proc = None
        self.terminal = None
        self.killed = False
        self.path = None

    @staticmethod
    def _signal_group(proc, sig):
        with suppress(ProcessLookupError):
            os.killpg(proc.pid, sig)

    def stop_timeout(self, active_count=1):
        # 默认预算和落盘时间已计入 STOP_TIMEOUT，更大的外部预算另留落盘时间。
        timeout = STOP_TIMEOUT + max(0, active_count - 1) * 5
        with suppress(ValueError, KeyError):
            budget = float(self.env["GEMINI_APP_STOP_BUDGET_SEC"])
            if budget == budget:  # 非 NaN
                budget = min(budget, MAX_CLI_STOP_BUDGET)
                if budget > CLI_STOP_BUDGET:
                    timeout = max(timeout, budget + STOP_BUDGET_MARGIN)
        return min(MAX_STOP_TIMEOUT, timeout)

    def cancel(self, timeout=None, *, shutdown=False):
        with self.lock:
            if self.terminal:
                return
            if self.proc and not self.cancelled and self.stop_deadline is None:
                if not shutdown:
                    self.stop_deadline = time.monotonic() + (
                        self.stop_timeout() if timeout is None else timeout)
                self._signal_group(self.proc, signal.SIGTERM)
            self.cancelled = True
            if shutdown:
                # shutdown 也接管已在等待取消的作业，撤销强杀期限。
                self.stop_deadline = None

    def command(self, args, timeout, tick=None):
        if not self.path:
            raise TaskError("找不到 GeminiDock，请检查插件设置中的路径")
        with self.lock:
            if self.cancelled:
                raise TaskError("已取消")
            self.proc = proc = subprocess.Popen(
                [self.path, *args], env=self.env, stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
        output, error = bytearray(), bytearray()
        readers = [threading.Thread(target=drain, args=pair, daemon=True)
                   for pair in ((proc.stdout, output), (proc.stderr, error))]
        for reader in readers:
            reader.start()
        deadline = time.monotonic() + timeout
        try:
            while proc.poll() is None and not self.cancelled:
                if time.monotonic() >= deadline:
                    raise TaskError("GeminiDock 命令超时，请检查应用状态")
                if tick:
                    tick(proc)
                with suppress(subprocess.TimeoutExpired):
                    proc.wait(timeout=0.25)
        finally:
            if proc.poll() is None:
                with self.lock:
                    if not self.cancelled and self.stop_deadline is None:
                        self.stop_deadline = time.monotonic() + self.stop_timeout()
                        self._signal_group(proc, signal.SIGTERM)
                    deadline = self.stop_deadline
                try:
                    proc.wait(timeout=None if deadline is None else max(0, deadline - time.monotonic()))
                except subprocess.TimeoutExpired:
                    with self.lock:
                        if self.stop_deadline is not None:
                            self.killed = True
                            self._signal_group(proc, signal.SIGKILL)
                    proc.wait()
            for reader in readers:
                reader.join(timeout=0.5)
            with self.lock:
                self.proc = None
            if tick:
                tick(proc)
        return (proc.returncode, output.decode("utf-8", "replace").strip(),
                error.decode("utf-8", "replace").strip())

    def prepare(self, workspace, tick=None):
        code, out, err = self.command(["prepare-pool", "--dir", str(workspace), "--count", "1"],
                                      ALLOCATE_TIMEOUT, tick)
        if code:
            raise TaskError(exit_message("创建专属对话", code, err, out))
        match = re.search(r"conv=(\S*)", out)
        if not match or not match[1] or "待发现" in match[1]:
            raise TaskError("未取得新对话 ID，已停止派发，请检查 Gemini.app 后重试")
        return match[1]

    def query(self, *args):
        code, out, _ = self.command(list(args), 10)
        if code in (0, 1):
            with suppress(ValueError):
                data = json.loads(out)
                if isinstance(data, dict):
                    return data
        return {}

    def mount(self, workspace):
        if not workspace:
            return None
        data = self.query("resolve-mount", "--dir", workspace, "--json")
        if data.get("ok") and data.get("folder_mode") == "unconnected":
            return ""
        if data.get("ok") and data.get("folder_mode") in ("exact", "parent") and data.get("mount_dir"):
            mount = os.path.realpath(data["mount_dir"])
            if os.path.commonpath([mount, os.path.realpath(workspace)]) == mount:
                return mount
        return None

    def diagnose(self, workspace):
        self.path = binary(self.settings)
        diag = {}
        try:
            code, out, _ = self.command(["check"], 10)
            diag["check"] = ("辅助功能权限未确认 · " + exit_message("检测", code)
                             if code else "辅助功能已授权")
            diag["app"] = next((s.split(":", 1)[1].strip() for s in out.splitlines()
                                if s.strip().startswith("Gemini.app:")), "状态未知")
            diag["available"] = code == 0
            model = self.query("read-model")
            if model.get("model_readable") and isinstance(model.get("model_tier"), str):
                diag["model"] = model.get("model_tier")
            diag["mount"] = self.mount(workspace)
            if workspace:
                pool = self.query("pool-free", "--dir", workspace, "--json")
                if (diag["mount"] and pool.get("mount_dir") == diag["mount"]
                        and "free_count" in pool and "busy_count" in pool):
                    diag["pool"] = f"空闲 {pool['free_count']} · 忙碌 {pool['busy_count']} · 合计 {pool['total_for_mount']}"
        except (TaskError, OSError, ValueError, TypeError, KeyError) as exc:
            diag["error"] = str(exc) if isinstance(exc, TaskError) else "检测异常，请检查 CLI 路径、权限和版本"
        return runner_info(self.settings, self.path, diag.get("available", False)), diag


class Turn(Job):
    def __init__(self, settings, request, cache, emit, warn):
        super().__init__(settings)
        self.request = request
        self.cache = Path(cache)
        self.emit = emit
        self.warn = warn
        self.phase = "queued"
        self.brief = self.task = self.state_file = None
        self.verified = False
        self.maybe_sent = False
        self.cid = (request.get("external_session_id") or "").strip()
        self.reported_cid = self.cid
        self.state_dir = Path(self.env.get("GEMINI_APP_RUN_STATE_DIR", "/tmp/gemini-app-run-state"))
        poll_sec = settings.get("poll_sec", 2)
        try:
            poll_sec = float(poll_sec)
        except (TypeError, ValueError):
            poll_sec = 2.0
        self.poll_interval = max(MIN_POLL_INTERVAL, poll_sec)
        self.next_state_poll = 0.0
        self._last_state = {}
        self._last_mtime_ns = None
        self.started = time.monotonic()
        self.next_ping = self.started + HEARTBEAT
        timeout_min = settings.get("timeout_min", 15)
        self.deadline = (
            self.started + timeout_min * 60 * MAX_CONTINUE_MULTIPLIER + DEADLINE_GRACE_SEC
        )

    def _latest_mtime_ns(self):
        if not self.task or not self.state_file:
            return None
        latest_ns = None
        for path in (self.task, self.state_file, self.task / ".alive", self.task / "result.md"):
            with suppress(OSError):
                mtime_ns = path.lstat().st_mtime_ns
                if latest_ns is None or mtime_ns > latest_ns:
                    latest_ns = mtime_ns
        return latest_ns

    def progress(self, label, status="in_progress"):
        minutes, seconds = divmod(int(time.monotonic() - self.started), 60)
        self.emit("tool_call", tool_name="GeminiDock", kind="execute",
                  call_id="geminidock-" + self.request["request_id"], status=status,
                  summary=f"Gemini.app {label} · {minutes}m{seconds:02d}s")

    def check_root(self):
        if self.root.is_symlink():
            raise TaskError("拒绝使用符号链接 .gemini-task")

    def state(self, pid):
        directory = self.state_dir / "tasks"
        files = [self.state_file] if self.state_file else directory.glob(f"*-{pid}.json")
        for file in files:
            try:
                data = json.loads(file.read_text(encoding="utf-8"))
            except (OSError, ValueError):
                continue
            if (not isinstance(data, dict) or data.get("pid") != pid
                    or not data.get("brief_src") or not data.get("dir")
                    or Path(data["brief_src"]).resolve() != self.brief
                    or Path(data["dir"]).resolve() != self.workspace):
                continue
            name = data.get("task_id")
            if not name or name in (".", "..") or Path(name).name != name:
                raise TaskError("任务 ID 无效")
            task = self.root / name
            self.check_root()
            if (task.is_symlink() or not task.is_dir() or task.resolve() != task
                    or (self.task and task != self.task)
                    or Path(data.get("task_dir", task)) != task
                    or Path(data.get("result_path", "")) != task / "result.md"):
                raise TaskError("任务目录或 result_path 越界，已拒绝访问")
            self.state_file, self.task = file, task
            return data
        return {}

    def monitor(self, proc):
        now = time.monotonic()
        active = proc.returncode is None
        if active and now >= self.deadline:
            raise TaskError("Gemini.app 已超过总时间上限")
        if self.phase != "allocating":
            if not active or (not self.cancelled and now >= self.next_state_poll):
                data = self.state(proc.pid)
                self._last_state = data
                self.next_state_poll = now + self.poll_interval
            else:
                data = self._last_state
            # 续跑可能覆盖前一次发送状态，本轮一旦观察到不确定就保留目录。
            self.maybe_sent = self.maybe_sent or data.get("maybe_sent") is True
            status = data.get("status")
            cid = (data.get("conv_id") or "").strip()
            if not active:
                phase = data.get("dispatch_phase")
                not_started = phase == "queued" and data.get("not_started") is True
                self.verified = (
                    not self.killed and phase != "sending" and not self.maybe_sent
                    and (data.get("stop_verified") is True
                         or (not_started and "stop_verified" not in data)))
            if self.cancelled:
                return
            if self.phase == "running" or status in ("running", "done"):
                dispatched = self.phase == "dispatching"
                self.phase = "running"
                self.cid = cid or self.cid
                if self.cid != self.reported_cid:
                    self.emit("external_session_id", external_session_id=self.cid)
                    self.reported_cid = self.cid
                if dispatched:
                    self.emit("turn_dispatched")
                    self.progress("运行中")
                    self._last_mtime_ns = self._latest_mtime_ns()
                    self.next_ping = max(self.next_ping, now + self.poll_interval)
            elif active and now >= self.dispatch_deadline:
                raise TaskError("Gemini.app 派发超时，请检查挂载与队列")
            if not active and proc.returncode == 0 and not data:
                raise TaskError("未找到属于本轮的任务状态，已拒绝读取结果")
        if active and self.phase == "running" and now >= self.next_ping:
            latest_ns = self._latest_mtime_ns()
            if latest_ns is not None:
                if time.time() - latest_ns / 1_000_000_000 >= STALE_TIMEOUT:
                    raise TaskError("任务状态和文件长时间无更新，已停止等待")
                if self._last_mtime_ns is None:
                    self._last_mtime_ns = latest_ns
                elif latest_ns > self._last_mtime_ns:
                    self._last_mtime_ns = latest_ns
                    self.emit("activity")
            self.next_ping = now + HEARTBEAT

    def execute(self):
        req = self.request
        if req.get("permission_mode", req.get("access_mode")) == "read_only":
            raise TaskError("Gemini.app 任务模式无法强制只读沙箱，GeminiDock 会自动批准部分工具确认。请切换为「跟随 CLI 原生」或「自动执行」。")
        if req.get("images"):
            raise TaskError("Gemini Task 暂不支持图片")
        self.progress("准备中")
        self.workspace = Path(req["workspace_path"]).resolve(strict=True)
        self.root = self.workspace / ".gemini-task"
        self.check_root()
        self.path = binary(self.settings)
        if not self.cid:
            self.progress("创建专属对话中")
            self.cid = self.prepare(self.workspace, self.monitor)
        if self.cancelled:
            return ""
        model = req.get("model") or "auto"
        self.emit("resolved_options", model=model, thinking_level=None)
        if self.cancelled:
            return ""
        self.check_root()
        self.cache.mkdir(parents=True, exist_ok=True)
        with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=self.cache,
                                         suffix=".md", delete=False) as brief:
            self.brief = Path(brief.name).resolve()
            brief.write(req["prompt"])
        args = ["--dir", str(self.workspace), "--brief", str(self.brief), "--conv-id", self.cid,
                "--timeout", str(self.settings.get("timeout_min", 15)),
                "--poll", str(self.settings.get("poll_sec", 2))]
        if model != "auto":
            args.extend(["--model", model])
        if not self.reported_cid:
            # 尽量靠近首次启动复核。上游 prepare-pool 尚不支持原子预留。
            try:
                pool = json.loads((self.state_dir / "conv_pool.json").read_text(encoding="utf-8"))
                entry = pool["conversations"][self.cid]
                if not isinstance(entry, dict):
                    raise TypeError("slot entry must be a dict")
                busy_pid = entry.get("busy_pid", 0)
                idle = (entry.get("status") == "idle"
                        and "turns" in entry and type(entry["turns"]) is int and entry["turns"] == 0
                        and "task_id" in entry and entry["task_id"] == ""
                        and type(busy_pid) is int and busy_pid == 0)
            except (OSError, ValueError, KeyError, TypeError, AttributeError) as exc:
                raise TaskError("无法核实新槽位状态，已停止派发，请重试") from exc
            if not idle:
                raise TaskError("新建的 Gemini.app 对话已被其他任务占用或使用，已停止派发，请重试")
        self.phase = "dispatching"
        self.next_state_poll = 0.0
        self._last_state = {}
        self._last_mtime_ns = None
        self.dispatch_deadline = time.monotonic() + DISPATCH_TIMEOUT
        self.progress("派发中")
        code, _, err = self.command(args, max(0, self.deadline - time.monotonic()), self.monitor)
        if code:
            # command 退出时的最后一次 monitor 已绕过节流，未绑定时也会按 PID 补查。
            raise TaskError(exit_message("任务", code, self._last_state.get("error"), err,
                                         prompt=req["prompt"]))
        self.phase = "finalizing"
        result = self.task / "result.md"
        if result.is_symlink() or not result.is_file() or result.resolve() != result:
            raise TaskError("result.md 缺失或不是本轮普通文件")
        text = result.read_text(encoding="utf-8").rstrip()
        prefix, _, last = text.rpartition("\n")
        if re.fullmatch(r"[\s\x60*]*DONE[\s\x60*]*", last):
            text = prefix.rstrip()
        if not text.strip():
            raise TaskError("result.md 正文为空，请重试")
        # 一个 Unicode 标量至多占用 4 个 UTF-8 字节。
        for offset in range(0, len(text), 6144):
            if self.cancelled:
                return ""
            self.emit("assistant_delta", text=text[offset:offset + 6144])
        return text[:240].strip() or "任务完成"

    def cleanup(self):
        if self.brief:
            self.brief.unlink(missing_ok=True)
        if self.maybe_sent or not self.task or not self.settings.get("cleanup_task_dir", True):
            return
        if self.terminal != "completed" and not (self.terminal == "cancelled" and self.verified):
            return
        if self.task.resolve() != self.task or self.root.is_symlink() or self.task.is_symlink():
            return
        for name in ("brief.md", "result.md", ".alive"):
            file = self.task / name
            with suppress(FileNotFoundError):
                if stat.S_ISREG(file.lstat().st_mode):
                    file.unlink()
        for folder in (self.task, self.root):
            with suppress(OSError):
                folder.rmdir()

    def run(self):
        with self.lock:
            if self.terminal or self.phase != "queued":
                return
            self.phase = "allocating"
        failure = None
        try:
            if not self.cancelled:
                summary = self.execute()
                if not self.cancelled:
                    self.progress("已完成，发送结果曾不确定，已保留任务目录供核对"
                                  if self.maybe_sent else "已完成", "completed")
        except TaskError as exc:
            failure = str(exc)
        except Exception as exc:
            failure = f"GeminiDock 执行异常（{type(exc).__name__}），请检查路径、权限及任务状态"
        with self.lock:
            self.terminal = "cancelled" if self.cancelled else "failed" if failure else "completed"
            self.phase = self.terminal
        if self.killed or (self.cancelled and self.brief and not self.verified):
            warning = "未能核实 Gemini.app 已停止，已保留任务目录供核对。"
            self.warn(warning)
            with suppress(TaskError):
                self.progress("未能核实已停止，已保留任务目录供核对。", "failed")
        elif self.maybe_sent:
            self.warn("Gemini.app 发送或续跑结果曾不确定，已保留任务目录供核对。")
        try:
            self.cleanup()
        except (OSError, RuntimeError):
            self.warn("交接文件清理未完成，请检查目录。")
        if self.terminal == "completed":
            self.emit("completed", summary=summary)
        elif self.terminal == "failed":
            self.emit("failed", message=failure)
        else:
            self.emit("cancelled")
