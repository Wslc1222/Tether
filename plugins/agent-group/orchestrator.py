"""群聊点名、成员轮次及接力编排。"""

from __future__ import annotations

import re
from dataclasses import dataclass, field
from hashlib import sha256
from pathlib import Path
from typing import Any, Callable, Iterable
from uuid import uuid4

import mcp
from prompts import build_identity_prompt, build_prompt, build_summary_prompt
from store import OPEN_RUNS, execution_key, execution_member, execution_name
from ui import clamp_thinking_level, member_default_service_tier, member_max_thinking_level, member_thinking_levels


HUMAN_SENDERS = {"user", "bot"}
DELIVERY_MODES = ("queue", "steer")
DISPATCH_TIMEOUT = 20
STREAM_FLUSH_INTERVAL = 0.5
TURN_OPTION_FIELDS = ("thinking_level", "service_tier")
STATUS_LABELS = {"running": "运行中", "queued": "排队中", "waiting": "等待中"}
CODE_SPANS = re.compile(
    r"(?<!`)(`{3,})(?!`)[\s\S]*?(?:(?<!`)\1`*(?!`)|\Z)"
    r"|(?<!`)(`{1,2})(?!`)[\s\S]*?(?<!`)\2(?!`)"
    r"|^ {0,3}(?P<tilde>~{3,})[^\n]*(?:\n|\Z)[\s\S]*?(?:^ {0,3}(?P=tilde)~*[ \t\r]*$|\Z)"
    r"|(?:\A|^[ \t]*\r?\n)(?:(?: {4}|\t)[^\n]*(?:\n|\Z)(?:^[ \t]*\r?\n)*)+",
    re.MULTILINE,
)


def _mention_pattern(names: dict[str, str]) -> re.Pattern[str] | None:
    if not names:
        return None
    alternatives = "|".join(re.escape(name) for name in sorted(names.values(), key=len, reverse=True))
    suffix = r"(?:\[([^\[\]\r\n]*)\]|【([^【】\r\n]*)】)?"
    return re.compile(rf"(?<![\w@-])@({alternatives})(?![\w-]){suffix}", re.IGNORECASE)


def parse_mention_levels(
    text: str, member_names: Iterable[str], sender_type: str = "user",
) -> dict[str, str | None]:
    names = {name.casefold(): name for name in member_names if name.casefold() != "all"}
    if sender_type in HUMAN_SENDERS:
        names["all"] = "all"
    pattern = _mention_pattern(names)
    if pattern is None:
        return {}
    mentions = {}
    for match in pattern.finditer(CODE_SPANS.sub(" ", text)):
        name = names.get(match[1].casefold())
        if name is not None and mentions.get(name) is None:
            mentions[name] = (match[2] or match[3] or "").strip().casefold() or None
    return mentions


def parse_mentions(text: str, member_names: Iterable[str], sender_type: str = "user") -> list[str]:
    return list(parse_mention_levels(text, member_names, sender_type))


_LINE_PREFIX = re.compile(r"^[ \t]*(?:(?:[-*+]|\d+[.)]|#+|>)[ \t]+)*$")
_CO_MENTION_SEP = re.compile(r"^[\s,，、/与和及&]*$")
_TRAILING_PUNCT = re.compile(r"[\s:：,，。.!！?？;；\-—~`'\")）】\]]+")
_PARAGRAPH_SPLIT = re.compile(r"\r?\n(?:[ \t]*(?:[-*_]{3,}[ \t]*)?\r?\n)+")


def _mask_code_spans(text: str) -> str:
    """用等长空格遮蔽代码块，保留原字符串精确下标以供定向截取。"""
    return CODE_SPANS.sub(lambda match: " " * (match.end() - match.start()), text)


def _strip_mentions_and_punct(text: str, pattern: re.Pattern[str]) -> str:
    return _TRAILING_PUNCT.sub("", pattern.sub("", text))


def extract_directed_content(
    text: str, target_name: str, member_names: Iterable[str], *, target_start: int | None = None,
) -> str:
    """从成员消息中提取面向目标成员的定向派单段，裁掉前置分析与其他成员的独立派单段。"""
    names = {name.casefold(): name for name in member_names if name.casefold() != "all"}
    canonical = names.get(target_name.casefold())
    pattern = _mention_pattern(names)
    if canonical is None or pattern is None:
        return text.strip()

    masked = _mask_code_spans(text)
    hits = [
        (match.start(), match.end(), names[match[1].casefold()])
        for match in pattern.finditer(masked)
        if match[1].casefold() in names
    ]
    target_indices = [
        i for i, (start, _, name) in enumerate(hits)
        if name == canonical and (target_start is None or start == target_start)
    ]
    if not target_indices:
        return text.strip()

    first_idx = target_indices[0]
    first_start, first_end, _ = hits[first_idx]
    # 向前吸收紧邻的并列点名（如 "@A @B 请一起核对"）以及行首装饰前缀。
    group_start = first_start
    prev_idx = first_idx
    while prev_idx > 0:
        p_start, p_end, _ = hits[prev_idx - 1]
        between = masked[p_end:group_start]
        if "\n" not in between and _CO_MENTION_SEP.match(between):
            group_start = p_start
            prev_idx -= 1
        else:
            break

    # 逐段派单时，同一个裸名也可以开始下一段。
    cut_end = len(text)
    last_mention_end = first_end
    for idx in range(first_idx + 1, len(hits)):
        m_start, m_end, m_name = hits[idx]
        between = masked[last_mention_end:m_start]
        if "\n" not in between and _CO_MENTION_SEP.match(between):
            last_mention_end = m_end
            continue
        if m_name != canonical or target_start is not None:
            line_start = text.rfind("\n", 0, m_start) + 1
            if _LINE_PREFIX.match(text[line_start:m_start]):
                cut_end = line_start
                break
        last_mention_end = m_end

    segment = text[group_start:cut_end].strip()
    if _strip_mentions_and_punct(segment, pattern):
        return segment

    # 若 @目标成员 位于句尾且其后无正文，回退到包含该点名的所在段落，避免发出空任务。
    para_start = 0
    for sep in _PARAGRAPH_SPLIT.finditer(masked):
        if sep.end() <= first_start:
            para_start = sep.end()
        elif sep.start() >= first_end:
            para = text[para_start:sep.start()].strip()
            if _strip_mentions_and_punct(para, pattern):
                return para
            break
    else:
        para = text[para_start:].strip()
        if _strip_mentions_and_punct(para, pattern):
            return para

    return text.strip()


def _error_hint(error: dict | None, fallback: str) -> str:
    message = " ".join(((error or {}).get("message") or "").split())
    return (message[:239] + "…" if len(message) > 240 else message) or fallback


@dataclass
class Dispatch:
    result: dict
    awaiting_host: bool = False
    notify: Callable[[], None] | None = None

    def resolve(self, delivery: str | None, error: str | None = None) -> None:
        if delivery is None:
            self.result["delivery"] = "failed"
            self.result["error"] = error
        else:
            self.result["delivery"] = delivery
        self.awaiting_host = False
        if self.notify is not None:
            notify, self.notify = self.notify, None
            notify()


@dataclass
class Turn:
    member_id: str
    group_id: str
    session_id: str | None
    topic_id: str
    run_id: str | None = None
    message_id: int | None = None
    request_id: str | None = None
    started: bool = False
    queued: bool = False
    cancelled: bool = False
    identity_prompt: str = ""
    thinking_level: str | None = None
    maximum_thinking_level: str | None = None
    automatic: bool = False
    auto_return: bool = False
    next_cursor: int = 0
    delivered: tuple[int, ...] = ()
    lead_deliveries: dict[str, list[int]] = field(default_factory=dict)
    image_sources: tuple[int, ...] = ()
    summary_until: int = 0
    summary_text: str = ""
    instance_slot: int | None = None
    waiting_for_options: bool = False
    entry_id: str | None = None
    trigger_id: int | None = None
    directed_name: str | None = None
    directed_start: int | None = None
    delivery_mode: str = "queue"
    dispatch: Dispatch | None = None
    steered_request_id: str | None = None
    pending_ownership: bool = False
    submitting_follow_up: bool = False
    submitting_prompt: bool = False
    timed_out: bool = False
    started_at: float | None = None
    last_activity_at: float = 0.0
    anonymous_tools: list[str] = field(default_factory=list)
    active_tools: dict[str, str] = field(default_factory=dict)
    finished_tool_ids: set[str] = field(default_factory=set)

    stalled_warned: bool = False
    paused_at: float | None = None
    option_sync: dict[str, str | None] | None = None
    submitted_options: dict[str, str] = field(default_factory=dict)
    queued_options: dict[str, str] | None = None
    effective_thinking_level: str | None = None
    effective_service_tier: str | None = None
    pending_reset: dict | None = None
    posted_to_group: bool = False
    delegated_via_post: bool = False
    posted_return_ids: list[int] = field(default_factory=list)
    segment_index: int = 0
    segment_reliable: bool = False
    segment_has_visible_output: bool = False
    segment_message_ids: list[int] = field(default_factory=list)
    has_steered_segments: bool = False

    @property
    def running_tools(self):
        return len(self.anonymous_tools) + len(self.active_tools)

    @property
    def key(self) -> tuple[str, str]:
        return execution_key(self.member_id, self.instance_slot, topic_id=self.topic_id)

    @property
    def sender(self) -> str:
        suffix = self.entry_id if self.entry_id is not None else f"summary:{self.key}"
        return f"plugin:agent-group:{suffix}"

    @property
    def request_options(self) -> dict[str, str]:
        return self.queued_options if self.queued_options is not None else self.submitted_options

    @property
    def pending_queue(self) -> bool:
        return not self.cancelled and not self.started and (
            self.queued or self.waiting_for_options
            or (self.submitting_follow_up and self.delivery_mode == "queue")
        )


def _usage_context_pair(usage: dict | None) -> tuple[Any, Any]:
    context = (usage or {}).get("context") or {}
    return (context.get("used_tokens"), context.get("window_tokens"))


class Orchestrator:
    def __init__(self, app: Any) -> None:
        self.app = app
        self.store = app.store
        self.turns: dict[tuple[str, str], Turn] = {}
        self.follow_ups: dict[str, Turn] = {}
        self.host_queues: dict[str, list[dict]] = {}
        self._paused_queues: set[str] = set()
        self._dispatches: dict[str, Dispatch] = {}
        self._dispatch_deadlines: dict[int, tuple[float, list[Dispatch]]] = {}
        self._expired_prompts: dict[str, Turn] = {}
        self._observed_requests: dict[str, str] = {}
        # 停止群聊轮次会先撤下 Turn，宿主随后仍会发送该请求的终态。
        self._group_requests: dict[str, tuple[str, str]] = {}
        self._session_status_since: dict[str, float] = {}
        self._running_sessions = {sid for sid, session in app.sessions.items() if session.get("status") == "running"}
        self._terminal_sessions: set[str] = set()
        self._observed_at = app.clock()
        self.pending_controls = set()
        self.removing_members = {}
        self.deferred_dispatches = {}
        self.approvals: dict[str, dict] = {}
        self.questions: dict[str, dict] = {}
        self._emitted_controls: set[tuple[str, str, str]] = set()
        self.usages: dict[str, dict] = {}
        self._session_ui_state: dict[str, tuple[Any, ...]] = {}
        self._seen_ahead: dict[tuple[str, str], set[int]] = {}
        self._controls_since_init: dict[str, set[str]] = {}
        self._pending_option_sync: dict[str, dict[str, str | None]] = {}
        self._syncing_session_options: set[str] = set()
        self._idle_during_option_sync: set[str] = set()
        self._pending_queue_resumes: dict[str, object] = {}
        self._option_waiters: dict[str, list[tuple[Callable[[], None], Callable[[str], None] | None]]] = {}
        self._queued_option_writeback: dict[str, dict[str, str | None]] = {}
        self.next_stream_flush_at: float | None = None

    def initialize(self) -> None:
        for session_id in self.store.session_bindings.keys() - self.app.sessions.keys():
            member = self.store.member_for_session(session_id)
            self.store.update_execution(member, session_id=None, last_seen_msg_id=0)
        for session_id in self.store.session_tags():
            def loaded_queue(ok: bool, result: Any, error: Any, sid: str = session_id) -> None:
                if ok and sid not in self.host_queues:
                    if result and self.app.sessions.get(sid, {}).get("status") != "running":
                        self._paused_queues.add(sid)
                    self._queue_updated(sid, result)

            self.app.rpc("core.list_queue", {"session_id": session_id}, loaded_queue)
        self.usages = {
            session_id: session["usage"]
            for session_id, session in self.app.sessions.items()
            if session.get("usage")
        }
        for key in ("approval", "question"):
            self._controls_since_init[key] = set()

            def loaded(ok: bool, result: Any, error: Any, kind: str = key) -> None:
                changed = self._controls_since_init.pop(kind)
                if ok:
                    for session_id, control in result.items():
                        if session_id not in changed:
                            self._control_updated(kind, session_id, control, emit_event=False)

            self.app.rpc(f"core.list_pending_{key}s", {}, loaded)

    def controls_for_group(self, group_id: str) -> list[dict]:
        return [control for topic in self.store.list_topics(group_id, status="active")
                for control in self.controls_for_topic(group_id, topic["id"])]

    def controls_for_topic(self, group_id: str, topic_id: str) -> list[dict]:
        controls = []
        for member in self.group_executions(group_id, topic_id=topic_id):
            session_id = member["session_id"]
            approval = self.approvals.get(session_id)
            question = self.questions.get(session_id)
            if approval:
                controls.append({"member": member, "approval": approval, "question": None})
            if question:
                controls.append({"member": member, "approval": None, "question": question})
        return controls

    def group_executions(
        self, group_id: str, members: list[dict] | None = None, *, include_unused: bool = False,
        topic_id: str | None = None, all_topics: bool = False,
    ) -> list[dict]:
        if all_topics:
            return [
                execution for topic in self.store.list_topics(group_id)
                for execution in self.group_executions(group_id, members, include_unused=include_unused,
                                                       topic_id=topic["id"])
            ]
        topic_id = topic_id or self.store.get_group(group_id)["topic_id"]
        if members is None:
            members = self.store.list_members(group_id, topic_id=topic_id)
        else:
            members = [member if member["topic_id"] == topic_id else
                       self.store.get_member(member["id"], topic_id=topic_id) for member in members]
        instances = {}
        for instance in self.store.list_member_instances(group_id, topic_id=topic_id):
            instances.setdefault(instance["member_id"], {})[instance["slot_index"]] = instance
        executions = []
        for member in members:
            if member["max_concurrency"] == 1:
                executions.append(member)
                continue
            slots = instances.get(member["id"], {})
            for slot in range(1, member["max_concurrency"] + 1):
                if slot in slots:
                    executions.append(execution_member(member, slots[slot]))
                elif include_unused:
                    executions.append({**member, "session_id": None, "instance_slot": slot})
        return executions

    def member_state(self, member: dict, *, live: bool = False) -> dict:
        session_id = member["session_id"]
        session = self.app.sessions.get(session_id, {})
        usage = self.usages.get(session_id) or session.get("usage") or {}
        context = usage.get("context") or {}
        window = context.get("window_tokens")
        turn = self.turns.get(execution_key(member["id"], member.get("instance_slot"), topic_id=member["topic_id"]))
        queued_count = (
            len(self.queued_for_member(
                member["group_id"], member["id"], member.get("instance_slot"), topic_id=member["topic_id"],
            )) if live else 0
        )
        if turn and turn.cancelled:
            status, status_hint = "running", "停止中"
        elif session_id in self.approvals:
            status, status_hint = "waiting", "待审批"
        elif session_id in self.questions:
            status, status_hint = "waiting", "待回答"
        elif (turn and not turn.queued) or (
            session.get("status") == "running" and session_id not in self._terminal_sessions
        ):
            status, status_hint = "running", "生成中"
        elif queued_count or (turn and turn.queued):
            status, status_hint = ("queued" if live else "running"), "排队中"
        else:
            status, status_hint = "idle", None
        state = {
            "status": status,
            "status_hint": status_hint,
            "context_percent": 100 * context["used_tokens"] / window if window else None,
            "model": usage.get("model") or session.get("model") or member["model"],
            "thinking_level": session.get("thinking_level"),
        }
        if live:
            since = self._session_status_since.get(session_id, self._observed_at)
            now = self.app.clock()
            if turn and turn.started_at is not None:
                since = turn.started_at
            state.update(
                running_seconds=int(max(0, now - since)) if status in ("running", "waiting") else 0,
                idle_seconds=int(max(0, now - since)) if status == "idle" and session_id else 0,
                queued_count=queued_count,
            )
        return state

    def topic_counts(self, group_id, topic_id):
        executions = self.group_executions(group_id, topic_id=topic_id, include_unused=True)
        running = waiting = stalled = 0
        host_queue = set()
        for member in executions:
            sid = member["session_id"]
            turn = self.turns.get(execution_key(member["id"], member.get("instance_slot"), topic_id=topic_id))
            waiting += (sid in self.approvals) + (sid in self.questions)
            stalled += bool(turn and turn.stalled_warned)
            if not self._has_control(sid):
                running += bool((turn and not turn.pending_queue) or (
                    self.app.sessions.get(sid, {}).get("status") == "running" and sid not in self._terminal_sessions
                ))
            host_queue.update((sid, item["id"]) for item in self.host_queues.get(sid, ()))
        queued = sum(len(run["pending_queue"]) for run in self.store.list_runs(group_id, OPEN_RUNS, topic_id=topic_id))
        for turn in self._all_turns():
            if turn.topic_id == topic_id and turn.pending_queue:
                if turn.queued:
                    host_queue.add((turn.session_id, turn.request_id))
                else:
                    queued += 1
        return dict(running_count=running, queued_count=queued + len(host_queue),
                    waiting_count=waiting, stalled_count=stalled)

    def _all_turns(self) -> Iterable[Turn]:
        yield from self.turns.values()
        yield from self.follow_ups.values()

    def _owns_turn(self, turn: Turn) -> bool:
        return self.turns.get(turn.key) is turn or self.follow_ups.get(turn.sender) is turn

    def group_token_total(self, group_id: str) -> int | None:
        tokens = []
        for session_id in self.store.group_session_ids(group_id):
            usage = self.usages.get(session_id) or self.app.sessions.get(session_id, {}).get("usage") or {}
            total = (usage.get("session_total") or {}).get("total_tokens")
            if total is not None:
                tokens.append(total)
        return sum(tokens) if tokens else None

    def member_changed(self, member_id: str, group_id: str) -> None:
        for key in list(self._seen_ahead):
            topic_id, execution_key_text = key
            template_id, _, slot = execution_key_text.partition("#")
            if template_id == member_id:
                execution = self.store.get_execution(member_id, int(slot) if slot else None, topic_id=topic_id)
                if not execution or not execution["session_id"]:
                    self._seen_ahead.pop(key)
        for kind, controls in (("approval", self.approvals), ("question", self.questions)):
            for session_id in list(controls):
                if self.store.member_for_session(session_id) is None:
                    controls.pop(session_id)
                    self._clear_emitted_controls(session_id, kind)
        for topic in self.store.list_topics(group_id, status="active"):
            self._pump(group_id, topic["id"])

    def start_new_topic(self, group_id: str, title: str | None = None) -> dict:
        topic = self.store.create_topic(group_id, title)
        self.app.sync_session_tags()
        self.app.group_changed(group_id)
        return {"topic": topic, "topic_id": topic["id"], "stopped_runs": 0, "reset_sessions": 0}

    def archive_topic(self, group_id: str, topic_id: str) -> dict:
        group = self.store.get_group(group_id, topic_id)
        if group is None or group["archived"]:
            raise ValueError("群聊不存在或已归档")
        self.stop(group_id, topic_id=topic_id)
        topic = self.store.archive_topic(group_id, topic_id)
        deleted = topic["status"] == "deleted"
        if deleted:
            self.app.main_pages.pop((group_id, topic_id), None)
            self.app.dirty_unread_sessions.pop(topic_id, None)
        if self.app.group_id == group_id and self.app.topic_id == topic_id:
            self.app.select_group(group_id, discard_current=deleted)
        self.app.session_tags_changed()
        self.app.group_changed(group_id)
        return topic

    def topic_activity(self, group_id: str, topic_id: str) -> str | None:
        executions = self.group_executions(group_id, topic_id=topic_id, include_unused=True)
        statuses = {self.member_state(execution)["status"] for execution in executions}
        if "waiting" in statuses:
            return "warning"
        if statuses - {"idle"} or self.store.list_runs(group_id, OPEN_RUNS, topic_id=topic_id):
            return "info"
        return None

    def post_message(
        self,
        group_id: str,
        content: str,
        sender_type: str = "user",
        sender_id: str | None = None,
        sender_name: str | None = None,
        reply_to_msg_id: int | None = None,
        instance_slot: int | None = None,
        images: list[dict] | None = None,
        delivery_mode: str | None = None,
        on_dispatched: Callable[[dict], None] | None = None,
        *, topic_id: str | None = None,
    ) -> dict:
        group = self.store.get_group(group_id, topic_id)
        if group is None or group["archived"]:
            raise ValueError("群聊不存在或已归档")
        normalized_content = content.strip()
        if not normalized_content and not images:
            raise ValueError("请输入消息")
        if sender_type not in HUMAN_SENDERS and sender_type != "member":
            raise ValueError("无效的消息来源")
        if delivery_mode is None:
            delivery_mode = (group["rules"].get("follow_up_mode", self.app.settings["follow_up_mode"])
                             if sender_type == "user" else "queue")
        if delivery_mode not in DELIVERY_MODES:
            raise ValueError("追问方式须为 queue 或 steer")
        topic_id = group["topic_id"]
        members = self.store.list_members(group_id, topic_id=topic_id)
        by_id = {member["id"]: member for member in members}
        reference = None
        if reply_to_msg_id is not None:
            reference = self.store.visible_message(reply_to_msg_id)
            if reference is None or reference["topic_id"] != topic_id:
                raise ValueError("引用的消息不在当前话题中")
            reply_to_msg_id = reference["id"]

        member = self.store.get_execution(sender_id, instance_slot, topic_id=topic_id) if sender_type == "member" and sender_id in by_id else None
        mentions, targets, mode, normalized_content = self._message_targets(
            group, content, by_id, sender_type, member, reference,
        )
        run = None
        image_sources = ()
        turn = None
        if sender_type in HUMAN_SENDERS and not (reference or mentions or targets or group["lead_member_id"]):
            self.app.toast("请 @成员 或在成员设置中指定一位 Lead")
        if member is not None:
            sender_id = member["id"]
            sender_name = execution_name(member, instance_slot)
            turn = self.turns.get(execution_key(member["id"], instance_slot, topic_id=topic_id))
            if turn is not None and turn.run_id and not turn.cancelled:
                run = self.store.get_run(turn.run_id)
                image_sources = turn.image_sources

        if sender_name is None:
            sender_name = {"user": "你", "bot": "Bot", "member": "执行器"}[sender_type]
        topic = self.store.get_topic(topic_id)
        message = self.store.append_message(
            group_id, sender_type, sender_name, normalized_content,
            sender_id=sender_id, relay_run_id=run["id"] if run else None, mentions=list(mentions),
            reply_to_msg_id=reply_to_msg_id, session_id=member["session_id"] if member else None,
            instance_slot=instance_slot, images=images, topic_id=topic_id,
            # 多段派单共享话题标题，沿用默认标题以免把一段任务写入其他槽位的身份提示。
            derive_title=not (len(targets) > 1 and any("target_start" in target for target in targets)),
        )
        if topic["status"] == "archived":
            self.store.reopen_topic(group_id, topic_id, select=False)
        if sender_type in HUMAN_SENDERS and topic["title_auto"]:
            self.app.session_tags_changed()
            if prompt_text := content.strip():
                self.app.generate_topic_title(group_id, topic_id, prompt_text)
        if turn is not None and turn.started and not turn.cancelled:
            turn.posted_to_group = True
            if targets:
                turn.delegated_via_post = True
                if run and run["status"] in OPEN_RUNS:
                    self._discard_posted_returns(turn, run)
            elif (turn.automatic and not turn.delegated_via_post and not member["is_lead"]
                  and run and run["status"] in OPEN_RUNS):
                self.store.update_run(run["id"], return_results=[*run["return_results"], message["id"]])
                turn.posted_return_ids.append(message["id"])
        pending = self._pending_entries(
            by_id, targets, message["id"], automatic=sender_type == "member", image_sources=image_sources,
            delivery_mode=delivery_mode,
        )
        if sender_type in HUMAN_SENDERS or (member is not None and pending and (
            run is None or run["status"] not in OPEN_RUNS
        )):
            run = self.store.create_run(group_id, message["id"], mode, pending)
            message = self.store.update_message(message["id"], relay_run_id=run["id"])
            if not pending:
                self.store.update_run(run["id"], status="completed")
        elif run is not None and run["status"] in OPEN_RUNS and pending:
            pending = self._enqueue_automatic(run, pending)
        else:
            pending = []

        dispatches = [
            Dispatch({"target": execution_name(by_id[entry["member_id"]], entry.get("instance_slot")),
                      "delivery": "queued", "queued_id": entry["id"]})
            for entry in pending
        ]
        self._dispatches.update((entry["id"], dispatch) for entry, dispatch in zip(pending, dispatches))

        if sender_type == "member" and member is not None and member["is_lead"]:
            self.app.on_lead_message(group_id, topic_id, message, member)
        self._pump(group_id, topic_id)
        self.app.group_changed(group_id)
        for entry, dispatch in zip(pending, dispatches):
            if self._dispatches.pop(entry["id"], None) is not None:
                # 轮转等待时也返回此项可取消的槽位。
                slot = self._queue_slot(by_id[entry["member_id"]], entry)
                dispatch.result["target"] = execution_name(by_id[entry["member_id"]], slot)
        posted = {**message, "dispatches": [dispatch.result for dispatch in dispatches]}

        def update_dispatch_counts() -> None:
            if not dispatches:
                return
            counts = {}
            for execution in self.group_executions(group_id, members, include_unused=True, topic_id=topic_id):
                slot = execution.get("instance_slot")
                counts[execution_name(execution, slot)] = len(self.queued_for_member(group_id, execution["id"], slot, topic_id=topic_id))
            for dispatch in dispatches:
                result = dispatch.result
                result["queued_count"] = counts.get(result["target"], 0)
                if result.get("delivery") != "queued":
                    result.pop("queued_id", None)

        def dispatches_ready() -> None:
            if not any(dispatch.awaiting_host for dispatch in dispatches):
                self._dispatch_deadlines.pop(message["id"], None)
                update_dispatch_counts()
                if on_dispatched is not None:
                    on_dispatched(posted)

        if any(dispatch.awaiting_host for dispatch in dispatches):
            for dispatch in dispatches:
                if dispatch.awaiting_host:
                    dispatch.notify = dispatches_ready
            if on_dispatched is not None:
                self._dispatch_deadlines[message["id"]] = (self.app.clock() + DISPATCH_TIMEOUT, dispatches)
            update_dispatch_counts()
        else:
            dispatches_ready()
        return posted

    def next_dispatch_deadline(self) -> float | None:
        return min((deadline for deadline, _ in self._dispatch_deadlines.values()), default=None)

    def expire_dispatches(self, now: float) -> None:
        expired = [
            dispatch for deadline, dispatches in self._dispatch_deadlines.values() if now >= deadline
            for dispatch in dispatches if dispatch.awaiting_host
        ]
        if not expired:
            return
        hint = "等待宿主确认分派超时"
        turns = {id(turn.dispatch): turn for turn in self._all_turns() if turn.dispatch is not None}
        groups = set()
        for dispatch in expired:
            if turn := turns.get(id(dispatch)):
                turn.timed_out = True
                if turn.submitting_prompt or turn.submitting_follow_up:
                    self._expired_prompts[turn.sender] = turn
                if turn.request_id is not None:
                    self._cancel_request(turn)
                    self._expired_prompts.pop(turn.sender, None)
                self._finish(turn, "failed", hint, pump=False)
                groups.add((turn.group_id, turn.topic_id))
            if dispatch.awaiting_host:
                dispatch.resolve(None, hint)
        for group_id, topic_id in groups:
            self._pump(group_id, topic_id)

    def _message_targets(
        self, group: dict, content: str, members: dict, sender_type: str, source: dict | None,
        reference: dict | None,
    ) -> tuple[dict, list[dict], str, str]:
        normalized = content.strip()
        mentions, targets = self._targets(
            content, list(members.values()), sender_type, source, trimmed_prefix=len(content) - len(content.lstrip()),
        )
        if sender_type not in HUMAN_SENDERS:
            return mentions, targets, "targeted", normalized
        if "all" in mentions:
            targets = []
            for item in members.values():
                slot = 1 if item["max_concurrency"] > 1 else None
                level = mentions.get(execution_name(item, slot)) or mentions.get(item["display_name"]) or mentions["all"]
                targets.append({"member_id": item["id"], "instance_slot": slot, "thinking_level": level})
            return mentions, targets, "round_robin", normalized
        if mentions or any(
            re.search(rf"(?<![\w@-])@{re.escape(item['display_name'])}-\d+(?![\w-])",
                      _mask_code_spans(content), re.IGNORECASE)
            for item in members.values() if item["max_concurrency"] > 1
        ):
            return mentions, targets, "targeted", normalized

        if reference is not None and reference["sender_type"] == "member":
            if member := members.get(reference["sender_id"]):
                slot = None if member["max_concurrency"] == 1 else (reference["instance_slot"] or 1)
                if slot is None or slot <= member["max_concurrency"]:
                    return {}, [{"member_id": member["id"], "instance_slot": slot}], "targeted", normalized
        if reference is not None and sender_type == "bot":
            return {}, [], "targeted", normalized
        if lead := members.get(group["lead_member_id"]):
            target = {"member_id": lead["id"]}
            if lead["max_concurrency"] > 1:
                target["excluded_slots"] = []
            if reference is not None:
                name = lead["display_name"]
                return {name: None}, [target], "targeted", f"@{name} {normalized}".rstrip()
            return {}, [target], "targeted", normalized
        return {}, [], "targeted", normalized

    def busy_steer_capabilities(
        self, group: dict, content: str, members: dict, reference: dict | None,
    ) -> set[bool]:
        _, targets, _, _ = self._message_targets(group, content, members, "user", None, reference)
        reserved = set()
        capabilities = set()
        for target in targets:
            member_id = target["member_id"]
            member = members[member_id]
            for slot in self._entry_slots(member, target):
                key = (member_id, slot)
                if key not in reserved and self._slot_available(member, slot):
                    reserved.add(key)
                    break
            else:
                capabilities.add(bool(self.app.runners.get(member["runner_id"], {}).get("supports_steer")))
        return capabilities

    def _targets(
        self, content: str, members: list[dict], sender_type: str, source: dict | None, *, trimmed_prefix: int = 0,
    ) -> tuple[dict, list[dict]]:
        names = {member["display_name"]: (member, None) for member in members}
        for member in members:
            if member["max_concurrency"] > 1:
                names.update({execution_name(member, slot): (member, slot)
                              for slot in range(1, member["max_concurrency"] + 1)})
        canonical = {name.casefold(): name for name in names}
        mentions = parse_mention_levels(content, names, sender_type)
        if source:
            mentions.pop(source["display_name"], None)
            mentions.pop(execution_name(source, source.get("instance_slot")), None)
        if not mentions or "all" in mentions:
            return mentions, []

        reserved = {}
        for name in mentions:
            member, slot = names[name]
            if slot is not None:
                reserved.setdefault(member["id"], set()).add(slot)
        pattern = _mention_pattern(canonical)
        masked = _mask_code_spans(content)
        hits = {}
        for match in pattern.finditer(masked):
            name = canonical[match[1].casefold()]
            if name not in mentions:
                continue
            starts = hits.setdefault(name, [])
            line_start = content.rfind("\n", 0, match.start()) + 1
            if not starts or _LINE_PREFIX.fullmatch(content[line_start:match.start()]):
                starts.append(match)

        member_hit_counts: dict[str, int] = {}
        for name in mentions:
            member, _ = names[name]
            member_hit_counts[member["id"]] = member_hit_counts.get(member["id"], 0) + len(hits[name])

        targets = []
        for name, level in mentions.items():
            member, slot = names[name]
            entry = {"member_id": member["id"], "instance_slot": slot, "thinking_level": level}
            if member["max_concurrency"] == 1:
                if sender_type == "member":
                    entry["target_name"] = name
                targets.append(entry)
                continue
            multi_segment = len(hits[name]) > 1
            if sender_type == "member" or member_hit_counts[member["id"]] > 1:
                entry.update(target_name=name, target_start=hits[name][0].start() - trimmed_prefix)
            if slot is not None:
                targets.append(entry)
                continue
            unavailable = reserved.get(member["id"], set())
            if not multi_segment:
                if len(unavailable) < member["max_concurrency"]:
                    targets.append({**entry, "excluded_slots": sorted(unavailable)})
                continue
            if len(unavailable) < member["max_concurrency"]:
                free = [
                    candidate for candidate in range(1, member["max_concurrency"] + 1)
                    if candidate not in unavailable and self._slot_available(member, candidate)
                ]
                for index, match in enumerate(hits[name]):
                    item = {
                        **entry,
                        "target_start": match.start() - trimmed_prefix,
                        "thinking_level": (match[2] or match[3] or "").strip().casefold() or None,
                    }
                    if index < len(free):
                        item["instance_slot"] = free[index]
                    else:
                        item["excluded_slots"] = sorted(unavailable)
                    targets.append(item)
        return mentions, targets

    def _reusable_session(self, member: dict) -> dict | None:
        session = self.app.sessions.get(member["session_id"])
        if session is None or session.get("runner_id", member["runner_id"]) != member["runner_id"]:
            return None
        model = member["model"]
        return session if model is None or session.get("model", model) == model else None

    def _slot_available(self, member: dict, slot: int | None) -> bool:
        key = execution_key(member["id"], slot, topic_id=member["topic_id"])
        execution = self.store.get_execution(member["id"], slot, topic_id=member["topic_id"])
        session_id = execution["session_id"] if execution and self._reusable_session(execution) else None
        paused = self._queue_paused(session_id)
        if any(turn.key == key and not (paused and turn.queued) for turn in self._all_turns()):
            return False
        return execution is None or (
            not self._has_control(session_id)
            and (paused or not self.host_queues.get(session_id))
            and self.app.sessions.get(session_id, {}).get("status") != "running"
        )

    def _queue_paused(self, session_id: str | None) -> bool:
        return session_id in self._paused_queues and (
            self.app.sessions.get(session_id, {}).get("status") != "running"
            or session_id in self._terminal_sessions
        )

    def _steer_interrupting(self, session_id: str) -> bool:
        return any(
            turn.session_id == session_id and not turn.cancelled and not turn.started and (
                turn.steered_request_id is not None
                or (turn.queued and turn.delivery_mode == "steer"
                    and turn.submitting_follow_up and not turn.submitted_options)
            )
            for turn in self._all_turns()
        )

    def _entry_slots(self, member: dict, entry: dict) -> list[int | None]:
        if member["max_concurrency"] == 1:
            return [None]
        if "excluded_slots" in entry:
            return [slot for slot in range(1, member["max_concurrency"] + 1) if slot not in entry["excluded_slots"]]
        return [entry.get("instance_slot") or 1]

    def _queue_slot(self, member: dict, entry: dict) -> int | None:
        slots = self._entry_slots(member, entry)
        for slot in slots:
            if self._slot_available(member, slot):
                return slot
        return next(iter(slots), None)

    def _thinking_limits(self, member: dict) -> tuple[tuple[str, ...], str | None]:
        runner = self.app.runners.get(member["runner_id"], {})
        session = self.app.sessions.get(member["session_id"], {})
        model = member["model"] or session.get("model")
        return member_thinking_levels(runner, model), member_max_thinking_level(runner, model, member["thinking_level"])

    def _pending_entries(
        self, members: dict, targets: list[dict], msg_id: int, *, automatic: bool,
        image_sources: tuple[int, ...] = (), delivery_mode: str = "queue",
    ) -> list[dict]:
        entries = []
        for target in targets:
            member_id = target["member_id"]
            slot = target.get("instance_slot")
            member = self.store.get_execution(member_id, slot, topic_id=members[member_id]["topic_id"]) if slot else members[member_id]
            levels, maximum = self._thinking_limits(member or members[member_id])
            entry = {**target, "id": uuid4().hex, "delivery_mode": delivery_mode, "msg_id": msg_id, "automatic": automatic,
                     "thinking_level": clamp_thinking_level(target.get("thinking_level"), maximum, levels)}
            if slot is None:
                entry.pop("instance_slot", None)
            if image_sources:
                entry["image_sources"] = image_sources
            entries.append(entry)
        return entries

    def _discard_posted_returns(self, turn: Turn, run: dict) -> None:
        if turn.posted_return_ids:
            posted_ids = set(turn.posted_return_ids)
            self.store.update_run(run["id"], return_results=[
                msg_id for msg_id in run["return_results"] if msg_id not in posted_ids
            ])
            turn.posted_return_ids.clear()

    def _enqueue_automatic(self, run: dict, entries: list[dict]) -> list[dict]:
        pending = run["pending_queue"]
        # 保留原排位，使用最新一次分派的档位。
        round_robin_entries = {
            execution_key(entry["member_id"], entry.get("instance_slot")): entry
            for entry in pending if not entry["automatic"]
        } if run["mode"] == "round_robin" else {}
        enqueued = []
        for entry in entries:
            slot = entry.get("instance_slot")
            if "excluded_slots" in entry and 1 not in entry["excluded_slots"]:
                slot = 1
            key = execution_key(entry["member_id"], slot)
            scheduled = round_robin_entries.pop(key, None)
            if scheduled is None:
                pending.append(entry)
                enqueued.append(entry)
                continue
            if slot is not None and "target_name" in entry:
                scheduled.update(msg_id=entry["msg_id"], target_name=entry["target_name"],
                                 target_start=entry["target_start"])
            scheduled.update(thinking_level=entry["thinking_level"], delivery_mode=entry["delivery_mode"], delegated=True)
            if "image_sources" in entry:
                sources = scheduled.get("image_sources", [])
                scheduled["image_sources"] = list(dict.fromkeys([*sources, *entry["image_sources"]]))
            enqueued.append(scheduled)
        if entries:
            self.store.update_run(run["id"], pending_queue=pending)
        return enqueued

    def _has_control(self, session_id: str | None) -> bool:
        return session_id in self.approvals or session_id in self.questions

    def _pump(self, group_id: str, topic_id: str) -> None:
        group = self.store.get_group(group_id, topic_id)
        if group is None or group["archived"] or self.store.get_topic(topic_id)["status"] != "active":
            return
        for initial in self.store.list_runs(group_id, OPEN_RUNS, topic_id=topic_id):
            # 派单回调可能已经推进接力状态。
            run = self.store.get_run(initial["id"])
            while run["status"] in OPEN_RUNS:
                jobs = [
                    turn for turn in self._all_turns()
                    if turn.run_id == run["id"] and not turn.cancelled
                ]
                urgent = [item for item in run["pending_queue"] if item.get("watchdog")]
                waiting = any(self._has_control(turn.session_id) for turn in jobs)
                if waiting and not urgent and (run["mode"] == "round_robin" or not run["pending_queue"]):
                    if run["status"] != "paused_by_control":
                        self.store.update_run(run["id"], status="paused_by_control")
                    break

                pending = run["pending_queue"]
                if not pending:
                    if not jobs and (returning := self._return_to_lead(group, run)) is not None:
                        run = returning
                        continue
                    status = "active" if jobs else "completed"
                    if run["status"] != status:
                        self.store.update_run(run["id"], status=status)
                    break
                if run["mode"] == "round_robin" and jobs and not urgent:
                    if run["status"] != "active":
                        self.store.update_run(run["id"], status="active")
                    break

                members = {member["id"]: member for member in self.store.list_members(group_id, topic_id=topic_id)}
                pending = [
                    entry for entry in pending if entry["member_id"] in members
                    and (entry.get("instance_slot") or 1) <= members[entry["member_id"]]["max_concurrency"]
                    and ("excluded_slots" not in entry or any(
                        slot not in entry["excluded_slots"]
                        for slot in range(1, members[entry["member_id"]]["max_concurrency"] + 1)
                    ))
                ]
                if pending != run["pending_queue"]:
                    run = self.store.update_run(run["id"], pending_queue=pending)
                    continue

                # 定向接力可跳过忙碌槽位，先启动其他任务。
                candidates = (
                    (urgent or pending[:1]) if run["mode"] == "round_robin"
                    else [*urgent, *(item for item in pending if not item.get("watchdog"))]
                )
                entry = None
                busy = False
                for candidate in candidates:
                    if candidate["member_id"] in self.removing_members:
                        continue
                    member = members[candidate["member_id"]]
                    slots = self._entry_slots(member, candidate)
                    busy_slots = []
                    for slot in slots:
                        active = self.turns.get(execution_key(member["id"], slot, topic_id=topic_id))
                        if active is not None and active.pending_reset is not None:
                            continue
                        if self._slot_available(member, slot):
                            entry = candidate
                            break
                        execution = self.store.get_execution(member["id"], slot, topic_id=topic_id)
                        if not execution or not (session := self._reusable_session(execution)):
                            continue
                        session_id = execution["session_id"]
                        waiting |= self._has_control(session_id)
                        if session_id in self._terminal_sessions and not (active and active.started):
                            continue
                        if active and ((not active.started and not active.queued) or active.cancelled or active.trigger_id is None):
                            continue
                        if active and not candidate.get("watchdog") and (
                            run["mode"] == "round_robin"
                            or (not candidate.get("auto_return") and active.trigger_id == candidate["msg_id"])
                        ):
                            continue
                        if any(turn.session_id == session_id and not turn.queued for turn in self.follow_ups.values()):
                            continue
                        if active is not None and session.get("permission_mode") != execution["permission_mode"]:
                            continue
                        if active is not None or session.get("status") == "running" or self._has_control(session_id):
                            busy_slots.append(slot)
                    if entry is None and busy_slots:
                        slot = min(busy_slots, key=lambda item: sum(
                            queued["queued_id"] != candidate.get("id")
                            for queued in self.queued_for_member(group_id, member["id"], item, topic_id=topic_id)
                        ))
                        entry, busy = candidate, True
                    if entry is not None:
                        break
                if entry is None:
                    status = "paused_by_control" if waiting else "active"
                    if run["status"] != status:
                        self.store.update_run(run["id"], status=status)
                    break

                if slot is not None:
                    member = self.store.get_execution(member["id"], slot, topic_id=topic_id) or execution_member(
                        member, self.store.get_or_create_instance(member["id"], slot, topic_id=topic_id),
                    )
                self.store.update_run(
                    run["id"], status="active", pending_queue=[item for item in pending if item is not entry],
                )
                self._start_turn(group, member, run["id"], entry, busy=busy)
                run = self.store.get_run(run["id"])

    def _start_turn(
        self, group: dict, member: dict, run_id: str, entry: dict, *, busy: bool,
    ) -> None:
        trigger_id = entry["msg_id"]
        slot = member.get("instance_slot")
        name = execution_name(member, slot)
        if member["session_id"] and self._reusable_session(member) is None:
            stale_session = member["session_id"]
            member = self.store.update_execution(member, session_id=None, last_seen_msg_id=0)
            self._pending_option_sync.pop(stale_session, None)
            self._option_waiters.pop(stale_session, None)
            self._queued_option_writeback.pop(stale_session, None)
            self.app.forget_session_unread(stale_session)
            self.app.session_tags_changed()
            self._seen_ahead.pop(execution_key(member["id"], slot, topic_id=group["topic_id"]), None)
        levels, maximum = self._thinking_limits(member)
        automatic = entry["automatic"] or entry.get("delegated", False)
        thinking = clamp_thinking_level(entry.get("thinking_level"), maximum, levels)
        if thinking is None and not automatic:
            thinking = clamp_thinking_level(member["delegated_thinking_level"], maximum, levels)
        dispatch = self._dispatches.pop(entry.get("id"), None)
        if dispatch is not None:
            dispatch.result["target"] = name
            dispatch.awaiting_host = True
        turn = Turn(
            member["id"], group["id"], member["session_id"], group["topic_id"], run_id,
            thinking_level=thinking, maximum_thinking_level=maximum, automatic=automatic, instance_slot=slot,
            auto_return=entry.get("auto_return", False),
            entry_id=entry.get("id") or uuid4().hex, trigger_id=trigger_id,
            directed_name=entry.get("target_name"), directed_start=entry.get("target_start"),
            delivery_mode=entry.get("delivery_mode", "queue"), dispatch=dispatch,
        )
        if not busy or turn.delivery_mode == "queue":
            self._ensure_reply(turn, member)
        primary = self.turns.get(turn.key)
        if primary is not None and primary.queued and self._queue_paused(primary.session_id):
            self.follow_ups[primary.sender] = primary
            self.turns[turn.key] = turn
        elif primary is not None:
            self.follow_ups[turn.sender] = turn
        else:
            self.turns[turn.key] = turn
        trigger = self.store.get_message(trigger_id)
        members = self.store.list_members(group["id"], topic_id=group["topic_id"])
        names = {item["display_name"].casefold(): item["display_name"] for item in members}
        for item in members:
            if item["max_concurrency"] > 1:
                for instance_slot in range(1, item["max_concurrency"] + 1):
                    instance_name = execution_name(item, instance_slot)
                    names[instance_name.casefold()] = instance_name
        directed = None
        if entry.get("target_name") is not None:
            directed = extract_directed_content(
                trigger["content"], entry["target_name"], names.values(), target_start=entry.get("target_start"),
            )
        if member["session_id"]:
            self._send_context(turn, group, member, trigger, directed, entry.get("image_sources", ()), busy=busy)
            return

        created_thinking_level = turn.thinking_level or turn.maximum_thinking_level
        service_tier = member["service_tier"]
        permission_mode = member["permission_mode"]

        def created(ok: bool, result: Any, error: Any) -> None:
            if self.turns.get(turn.key) is not turn:
                return
            current = self.store.get_execution(turn.member_id, slot, topic_id=turn.topic_id)
            if ok and not turn.cancelled and current is not None and current["session_id"] is None:
                turn.session_id = result["id"]
                resolved = {**result}
                resolved.setdefault("runner_id", member["runner_id"])
                resolved.setdefault("model", member["model"])
                resolved.setdefault("thinking_level", created_thinking_level)
                resolved.setdefault("service_tier", service_tier)
                resolved.setdefault("permission_mode", permission_mode)
                existing = self.app.sessions.get(turn.session_id)
                if existing is None:
                    self.app.sessions[turn.session_id] = resolved
                else:
                    existing.update({
                        k: v for k, v in resolved.items()
                        if k in ("model", "thinking_level", "service_tier", "permission_mode", "status")
                    })
                current = self.store.update_execution(current, session_id=turn.session_id)
                self._seen_ahead.pop(turn.key, None)
                self.store.update_message(turn.message_id, session_id=turn.session_id)
                self.app.sync_session_tags()
                self.app.group_changed(turn.group_id)
            if turn.cancelled or current is None:
                self._finish(turn, "cancelled")
            elif not ok or turn.session_id is None:
                self._finish(turn, "failed", _error_hint(error, "创建成员会话失败"))
            else:
                self._send_context(
                    turn, self.store.get_group(turn.group_id, turn.topic_id), current, trigger, directed, entry.get("image_sources", ()),
                )

        text = (directed if directed is not None else trigger["content"]).lstrip()
        names["all"] = "all"
        pattern = _mention_pattern(names)
        while pattern is not None and (mention := pattern.match(text)):
            text = text[mention.end():].lstrip()
        title = " ".join(text.split())
        if len(title) > 40:
            title = f"{title[:39]}…"

        self.app.rpc("core.create_session", {
            "managed": True,
            "workspace_id": group["workspace_id"],
            "runner_id": member["runner_id"],
            "title": title or name,
            "model": member["model"],
            "thinking_level": created_thinking_level,
            "service_tier": service_tier,
            "permission_mode": permission_mode,
        }, created)

    def _ensure_reply(self, turn: Turn, member: dict, hint: str | None = None) -> None:
        if turn.message_id is not None or turn.trigger_id is None:
            return
        message = self.store.append_message(
            turn.group_id, "member", execution_name(member, turn.instance_slot),
            sender_id=turn.member_id, relay_run_id=turn.run_id, reply_to_msg_id=turn.trigger_id,
            session_id=turn.session_id, instance_slot=turn.instance_slot, status="streaming", tool_hint=hint,
            topic_id=turn.topic_id, directed_name=turn.directed_name, directed_start=turn.directed_start,
        )
        turn.message_id = message["id"]
        turn.segment_message_ids.append(turn.message_id)

    def _identity_prompt(self, group: dict, member: dict) -> str:
        return build_identity_prompt(
            group, member, self.store.list_members(group["id"], topic_id=group["topic_id"]), self.app.runners, self.app.sessions,
            instance_slot=member.get("instance_slot"), topic=self.store.get_topic(group["topic_id"]),
        )

    def _send_context(
        self, turn: Turn, group: dict, member: dict, trigger: dict, directed: str | None,
        inherited_sources: Iterable[int], *, busy: bool = False,
    ) -> None:
        cursor = member["last_seen_msg_id"]
        seen_ahead = self._seen_ahead.get(turn.key, set())
        trigger_id = trigger["id"]
        run = self.store.get_run(turn.run_id) if turn.run_id else None
        messages: list[dict[str, Any]] = []
        if turn.auto_return and run is not None:
            messages = self.store.unread_run_messages(run, member["id"])
            baseline_id = run["trigger_msg_id"]
            if cursor < baseline_id and baseline_id not in seen_ahead:
                baseline = self.store.get_message(baseline_id)
                messages = [
                    {**baseline, "quoted": True},
                    *(message for message in messages if message["id"] != baseline_id),
                ]
            turn.next_cursor = cursor
        elif run is not None and run["mode"] == "round_robin" and (turn.instance_slot is None or directed is None):
            context = self.store.run_context_messages(group["id"], turn.run_id, member["id"], cursor, turn.instance_slot)
            messages = [message for message in context if message["id"] not in seen_ahead]
            if trigger is not None and all(message["id"] != trigger["id"] for message in messages):
                messages.append(trigger)
            if trigger is not None and trigger.get("reply_to_msg_id") is not None:
                ref = self.store.get_message(trigger["reply_to_msg_id"])
                if ref is not None and all(message["id"] != ref["id"] for message in messages):
                    messages.insert(0, {**ref, "quoted": True})
            newest = max([cursor, trigger_id, *seen_ahead, *(message["id"] for message in context)])
            turn.next_cursor = max(cursor, self.store.context_watermark(
                group["id"], member["id"], newest, turn.instance_slot, topic_id=turn.topic_id,
            ))
        else:
            if trigger is not None:
                if trigger["sender_type"] in HUMAN_SENDERS and trigger.get("reply_to_msg_id") is not None:
                    ref = self.store.get_message(trigger["reply_to_msg_id"])
                    if ref is not None and ref["id"] != trigger["id"]:
                        messages.append({**ref, "quoted": True})
                messages.append({**trigger, "content": directed} if directed is not None else trigger)
            turn.next_cursor = max(cursor, trigger_id)

        turn.delivered = tuple(message["id"] for message in messages if message["status"] == "completed")
        if member["is_lead"]:
            for message in messages:
                if message["relay_run_id"] and message["status"] == "completed":
                    turn.lead_deliveries.setdefault(message["relay_run_id"], []).append(message["id"])

        # 汇回只补同一接力中引用的图片，定向接力仍沿用上一棒收到的图片。
        included_ids = {message["id"] for message in messages}
        references = (
            message["reply_to_msg_id"] for message in messages
            if message["reply_to_msg_id"] is not None and not message.get("quoted")
        )
        image_sources = (*references, *inherited_sources) if not turn.auto_return else references
        for message_id in dict.fromkeys(image_sources):
            if message_id not in included_ids:
                source = self.store.get_message(message_id)
                if source is not None and source["images"] and (
                    not turn.auto_return or source["relay_run_id"] == turn.run_id
                ):
                    messages.append({**source, "content": "", "quoted": True})
        turn.image_sources = tuple(message["id"] for message in messages if message["images"])

        identity = self._identity_prompt(group, member)
        if not member["prompt_seeded"] or member["identity_prompt_hash"] != sha256(identity.encode()).hexdigest():
            turn.identity_prompt = identity
        activity = []
        for execution in self.group_executions(group["id"], include_unused=True, topic_id=turn.topic_id):
            slot = execution.get("instance_slot")
            if execution_key(execution["id"], slot, topic_id=turn.topic_id) == turn.key:
                continue
            state = self.member_state(execution, live=True)["status"]
            if state != "idle":
                activity.append(f"{execution_name(execution, slot)}：{STATUS_LABELS[state]}")
        notices = [f"[当前运行状态] {'；'.join(activity)}"] if activity else []
        if turn.auto_return:
            notices.append("[接力汇回] 本轮分派的成员任务已全部结束，请结合以上回复决定继续派单或向用户汇报。")
        if (cursor == 0 and not member["prompt_seeded"] and not member.get("skip_history_restore")
                and self.store.has_previous_session(turn.topic_id, member["id"], turn.instance_slot, turn.session_id)):
            history = self._restored_history(turn, group, member, trigger_id, included_ids)
            if history:
                notices.append("[恢复话题历史]\n" + history)
        prompt = build_prompt(messages, turn.identity_prompt, "\n\n".join(notices))
        self._submit(turn, prompt, member, messages, busy=busy)

    def _restored_history(self, turn: Turn, group: dict, member: dict, before_id: int, included_ids: set) -> str:
        history = self.store.list_messages(
            turn.group_id, after_id=group["summary_until_msg_id"], before_id=before_id,
            topic_id=turn.topic_id, limit=20, latest=True,
            completed_dialogue=True,
        )
        if not history:
            return ""
        dispatches = {}
        for dispatch in self.store.historical_dispatches(
            turn.topic_id, member["id"], turn.instance_slot, tuple(message["id"] for message in history),
        ):
            dispatches.setdefault(dispatch["reply_to_msg_id"], []).append(dispatch)

        names = {
            execution_name(item, slot)
            for item in self.store.list_members(turn.group_id, topic_id=turn.topic_id)
            for slot in (None, *range(1, item["max_concurrency"] + 1)) if slot is None or item["max_concurrency"] > 1
        }
        slot = turn.instance_slot
        target_name = member["display_name"]
        own_names = {execution_name(member, slot)}
        legacy_first_slot = execution_name(member, 1)
        if slot is None and legacy_first_slot not in names:
            own_names.add(legacy_first_slot)
            names.add(legacy_first_slot)
        remaining = 24_000
        rows = []
        for message in reversed(history):
            msg_id = message["id"]
            if msg_id in included_ids:
                continue
            content = message["content"]
            saved = dispatches.get(msg_id, ())
            directed = [item for item in saved if item["directed_name"]]
            known_names = names | set(message["mentions"])
            if directed:
                content = "\n\n".join(dict.fromkeys(
                    extract_directed_content(content, item["directed_name"], known_names | {item["directed_name"]},
                                             target_start=item["directed_start"])
                    for item in directed
                ))
            else:
                mentions = parse_mention_levels(content, known_names, message["sender_type"])
                if mentions and "all" not in mentions:
                    recipients = [name for name in mentions if name in own_names or (saved and name == target_name)]
                    if not recipients:
                        continue
                    name = recipients[0]
                    pattern = _mention_pattern({name.casefold(): name})
                    # 旧回复没有保存原始段落起点时，重复裸点名无法可靠还原槽位。
                    if len(list(pattern.finditer(_mask_code_spans(content)))) != 1:
                        continue
                    content = extract_directed_content(content, name, mentions)
                elif not mentions and not saved and message["sender_type"] in HUMAN_SENDERS and message["reply_to_msg_id"]:
                    reference = self.store.get_message(message["reply_to_msg_id"])
                    if reference and reference["sender_type"] == "member" and (
                        reference["sender_id"] != member["id"]
                        or (reference["instance_slot"] or 1) != (slot or 1)
                    ):
                        continue
            raw = f"[{message['sender_name']}] {content or ('[图片]' if message['images'] else '')}"
            row = raw.encode("utf-8")[:min(remaining, 4_000)].decode("utf-8", errors="ignore")
            rows.append(row)
            remaining -= len(row.encode("utf-8")) + 1
            if remaining <= 0:
                break
        return "\n".join(reversed(rows))

    def _persisted_session_options(self, member: dict, session: dict) -> dict:
        levels, maximum = self._thinking_limits(member)
        level = clamp_thinking_level(member["delegated_thinking_level"], maximum, levels)
        runner = self.app.runners.get(member["runner_id"], {})
        tier = member["service_tier"]
        default_tier = member_default_service_tier(runner, member["model"] or session.get("model"))
        if tier is None and session.get("service_tier") == default_tier:
            tier = default_tier
        return {
            "permission_mode": member["permission_mode"],
            "thinking_level": level or maximum or member["thinking_level"],
            "service_tier": tier,
        }

    def sync_session_options(self, session_id: str, on_synced=None, on_failed=None, *, defer=False) -> None:
        if on_synced is not None:
            self._option_waiters.setdefault(session_id, []).append((on_synced, on_failed))
        # 即使此刻快照看似已符合配置，也要在更早的在途请求结束后重新比对。
        self._pending_option_sync.setdefault(session_id, {})
        if not defer:
            self._flush_pending_option_sync(session_id)

    def _update_session_options(self, session_id: str, changes: dict, done) -> None:
        self._idle_during_option_sync.discard(session_id)
        self._syncing_session_options.add(session_id)

        def updated(ok: bool, result: Any, error: Any) -> None:
            self._syncing_session_options.discard(session_id)
            observed_idle = session_id in self._idle_during_option_sync
            self._idle_during_option_sync.discard(session_id)
            session = self.app.sessions.get(session_id)
            if session is None:
                return
            if ok:
                applied = {key: (result or {}).get(key, value) for key, value in changes.items()}
                session.update(applied)
                if applied != changes:
                    ok, error = False, {"message": "宿主返回的会话设置与请求不一致"}
            retry_busy = (not ok and (error or {}).get("code") == "busy" and observed_idle
                          and session.get("status") != "running")
            done(ok, error, retry_busy)
            if session_id not in self._pending_option_sync and session_id in self._option_waiters:
                self._flush_pending_option_sync(session_id)
            if member := self.store.member_for_session(session_id):
                self.app.group_changed(member["group_id"])

        self.app.rpc("core.update_session", {"session_id": session_id, **changes}, updated)

    def _flush_pending_option_sync(self, session_id: str | None) -> None:
        if not session_id or session_id in self._syncing_session_options or (
            session_id not in self._pending_option_sync and session_id not in self._option_waiters
            and session_id not in self._queued_option_writeback
        ):
            return
        session = self.app.sessions.get(session_id)
        member = self.store.member_for_session(session_id)
        if session is None or member is None:
            self._pending_option_sync.pop(session_id, None)
            self._option_waiters.pop(session_id, None)
            self._queued_option_writeback.pop(session_id, None)
            return

        if session_id in self._pending_option_sync:
            options = self._persisted_session_options(member, session)
            changes = {key: value for key, value in options.items() if session.get(key) != value}
            if not changes:
                self._pending_option_sync.pop(session_id)
            else:
                self._pending_option_sync[session_id] = changes
                if session.get("status") == "running":
                    return
                self._queued_option_writeback.pop(session_id, None)

                def synced(ok, error, retry_busy):
                    if ok or retry_busy:
                        self._flush_pending_option_sync(session_id)
                        return
                    hint = _error_hint(error, "更新会话失败")
                    self.app.toast(f"成员会话 {session_id} 的设置待同步：{hint}", "warning")
                    if (error or {}).get("code") != "busy":
                        for _, callback in self._option_waiters.pop(session_id, ()):
                            if callback is not None:
                                callback(hint)

                self._update_session_options(session_id, changes, synced)
                return

        while waiters := self._option_waiters.get(session_id):
            if session_id in self._syncing_session_options or session_id in self._pending_option_sync:
                return
            ready, _ = waiters.pop(0)
            if not waiters:
                self._option_waiters.pop(session_id)
            ready()

        if (session_id not in self._queued_option_writeback or session.get("status") == "running"
                or any(turn.session_id == session_id and not turn.cancelled
                       and not (turn.queued and self._queue_paused(session_id)) for turn in self._all_turns())):
            return
        changes = {key: value for key, value in self._queued_option_writeback.pop(session_id).items()
                   if session.get(key) != value}
        if changes:
            def written(ok, _error, retry_busy):
                if not ok and session_id not in self._pending_option_sync:
                    self._queued_option_writeback[session_id] = changes
                if retry_busy or session_id in self._pending_option_sync:
                    self._flush_pending_option_sync(session_id)

            self._update_session_options(session_id, changes, written)

    def _submit(self, turn: Turn, prompt: str, member: dict, messages: list[dict], *, busy: bool = False) -> None:
        session_id = turn.session_id

        def wait_for_session_options(*, defer=False):
            def resumed():
                if not self._owns_turn(turn) or turn.cancelled:
                    return
                turn.waiting_for_options = False
                current = self.store.member_for_session(session_id)
                if current is None:
                    self._finish(turn, "failed", "成员会话已解绑")
                    return
                self._submit(turn, prompt, current, messages)

            def failed(hint):
                self._finish(turn, "failed", hint)

            turn.waiting_for_options = True
            self.sync_session_options(session_id, resumed, failed, defer=defer)
            if (defer or self.app.sessions.get(session_id, {}).get("status") == "running") and (
                turn.dispatch is not None and turn.dispatch.awaiting_host
            ):
                turn.dispatch.resolve("queued")

        if session_id in self._syncing_session_options or session_id in self._pending_option_sync:
            wait_for_session_options()
            return

        runner_id = member["runner_id"]
        base_params = {"session_id": turn.session_id, "sender": turn.sender, "prompt": prompt}
        if self.app.runners.get(runner_id, {}).get("supports_images"):
            images = {image["path"]: image for message in messages for image in message["images"]}
            # v3 也接受文件附件，使用已落盘的图片可避免重复传输 Base64。
            attachments = [
                {"path": path, "mime_type": image["media_type"], "name": image.get("filename")}
                for path, image in images.items() if Path(path).is_file()
            ]
            if attachments:
                base_params["images"] = attachments
        session = self.app.sessions.get(turn.session_id, {})
        changes = {}
        default_service_tier = None
        desired_level = turn.thinking_level or turn.maximum_thinking_level
        if turn.trigger_id is not None:
            if desired_level != session.get("thinking_level"):
                changes["thinking_level"] = desired_level
            service_tier = member["service_tier"]
            current_tier = session.get("service_tier")
            if service_tier is None and current_tier is not None:
                default_service_tier = member_default_service_tier(
                    self.app.runners.get(runner_id, {}), session.get("model") or member["model"],
                )
            if current_tier != (service_tier or default_service_tier):
                changes["service_tier"] = service_tier
        if session.get("permission_mode") != member["permission_mode"]:
            changes["permission_mode"] = member["permission_mode"]

        if "permission_mode" in changes and (busy or session.get("status") == "running"):
            wait_for_session_options()
            return

        def dispatch(synced: dict) -> None:
            if not self._owns_turn(turn):
                return
            if turn.cancelled:
                self._finish(turn, "cancelled")
                return
            if turn.member_id in self.removing_members:
                # 取消回执未齐时保留尚未发送的指令，移除失败才恢复分派。
                self.deferred_dispatches[turn.member_id].append(lambda: dispatch(synced))
                return
            params = dict(base_params)
            if desired_level is not None:
                params["thinking_level"] = desired_level
            pending = {key: value for key, value in changes.items() if value != synced.get(key)}
            params.update({key: value for key, value in pending.items()
                           if value is not None and key != "permission_mode"})
            if "service_tier" in pending and pending["service_tier"] is None and default_service_tier is not None:
                params["service_tier"] = default_service_tier

            def follow_up() -> None:
                if session_id in self._syncing_session_options or session_id in self._pending_option_sync:
                    wait_for_session_options()
                    return
                follow_up_params = {**params, "mode": turn.delivery_mode}
                if turn.delivery_mode == "steer":
                    active = self.turns.get(turn.key)
                    effective_level = synced.get("thinking_level")
                    effective_tier = synced.get("service_tier")
                    default_tier = member_default_service_tier(
                        self.app.runners.get(runner_id, {}), synced.get("model") or member["model"],
                    )
                    if active and active.started and active.session_id == turn.session_id:
                        effective_level = active.effective_thinking_level
                        effective_tier = active.effective_service_tier
                    effective_tier = effective_tier or default_tier
                    desired_tier = member["service_tier"] or default_tier
                    if desired_level == effective_level:
                        follow_up_params.pop("thinking_level", None)
                    if desired_tier == effective_tier:
                        follow_up_params.pop("service_tier", None)
                    elif desired_tier is not None:
                        follow_up_params["service_tier"] = desired_tier
                turn.option_sync = pending
                turn.submitted_options = {key: follow_up_params[key] for key in TURN_OPTION_FIELDS
                                          if key in follow_up_params}
                turn.submitting_follow_up = True
                if turn.delivery_mode == "steer":
                    self.app.group_changed(turn.group_id)

                def accepted(ok: bool, result: Any, error: Any) -> None:
                    turn.submitting_follow_up = False
                    if turn.timed_out:
                        if not ok:
                            self._expired_prompts.pop(turn.sender, None)
                        elif result["outcome"] == "steered":
                            # 内核返回原轮 ID，独立续聊的 ID 由队列或 prompt 事件确认。
                            turn.steered_request_id = result["request_id"]
                            if turn.request_id is not None:
                                self._cancel_expired_prompt(turn, turn.request_id)
                        else:
                            queued = result["outcome"] == "queued"
                            self._cancel_expired_prompt(turn, result["queued_id" if queued else "request_id"], queued)
                        return
                    if ok:
                        outcome = result["outcome"]
                        if outcome == "steered":
                            self._steered(turn, result["request_id"])
                        else:
                            queued = outcome == "queued"
                            self._accepted(turn, result["queued_id" if queued else "request_id"], queued=queued)
                        if turn.dispatch is not None and turn.dispatch.awaiting_host:
                            turn.dispatch.resolve(outcome)
                        self._pump(turn.group_id, turn.topic_id)
                        if outcome == "queued":
                            self.app.group_changed(turn.group_id)
                    elif not turn.started:
                        hint = _error_hint(error, "提交成员追问失败")
                        if self._owns_turn(turn):
                            self._finish(turn, "failed", hint)
                        elif turn.dispatch is not None and turn.dispatch.awaiting_host:
                            turn.dispatch.resolve(None, hint)

                self.app.rpc("core.submit_follow_up", follow_up_params, accepted)

            def sent(ok: bool, result: Any, error: Any) -> None:
                turn.submitting_prompt = False
                if turn.timed_out:
                    if ok and result.get("request_id"):
                        self._cancel_expired_prompt(turn, result["request_id"])
                    else:
                        self._expired_prompts.pop(turn.sender, None)
                    return
                if ok and result.get("request_id"):
                    steered = result.get("steered") or result.get("delivery") == "steered"
                    if steered:
                        self._steered(turn, result["request_id"])
                    else:
                        self._accepted(turn, result["request_id"])
                    if turn.dispatch is not None and turn.dispatch.awaiting_host:
                        turn.dispatch.resolve("steered" if steered else "started")
                elif not turn.cancelled and not turn.started and (error or {}).get("code") == "busy":
                    follow_up()
                elif not turn.started:
                    self._finish(turn, "failed", _error_hint(error, "发送成员指令失败"))

            if busy or self.app.sessions.get(turn.session_id, {}).get("status") == "running":
                follow_up()
            else:
                turn.submitted_options = {key: params[key] for key in TURN_OPTION_FIELDS
                                          if key in params}
                turn.submitting_prompt = True
                self.app.rpc("core.send_prompt", params, sent)

        if changes and not busy and session.get("status") != "running":
            def updated(ok: bool, error: Any, retry_busy: bool) -> None:
                if not self._owns_turn(turn) or turn.cancelled:
                    if turn.cancelled:
                        self._finish(turn, "cancelled")
                    self._flush_pending_option_sync(session_id)
                    return
                if session_id in self._pending_option_sync:
                    wait_for_session_options(defer=not retry_busy and not ok and (error or {}).get("code") == "busy")
                    return
                if not ok and "permission_mode" in changes:
                    if (error or {}).get("code") == "busy":
                        wait_for_session_options(defer=not retry_busy)
                    else:
                        self._finish(turn, "failed", _error_hint(error, "同步成员执行权限失败"))
                    return
                if not ok:
                    self._queued_option_writeback[session_id] = changes
                dispatch(self.app.sessions[session_id])

            self._update_session_options(session_id, changes, updated)
        else:
            dispatch(session)

    def _claim_group_request(self, turn: Turn) -> None:
        turn.segment_reliable = True
        self._group_requests[turn.session_id] = (turn.group_id, turn.request_id)
        self.app.sync_session_notifications()
        self.app.track_session_unread(turn.group_id, turn.session_id, turn.request_id, read_if_visible=False)

    def _steered(self, turn: Turn, original_id: str) -> None:
        if not self._owns_turn(turn):
            return
        turn.steered_request_id = original_id
        if not turn.started:
            return
        # steered 返回原请求 ID。打断后另启的轮次有自己的 ID，只有新轮次归群聊。
        if turn.request_id == original_id:
            if self._group_requests.get(turn.session_id) == (turn.group_id, original_id):
                self._group_requests.pop(turn.session_id)
                self.app.forget_session_unread(turn.session_id)
                self.app.sync_session_notifications()
        elif turn.pending_ownership:
            self._claim_group_request(turn)
        turn.pending_ownership = False

    def _accepted(self, turn: Turn, request_id: str, queued: bool = False) -> None:
        if not self._owns_turn(turn):
            if turn.cancelled and turn.request_id is None:
                turn.request_id = request_id
                turn.queued = queued
                self._cancel_request(turn)
            return
        if turn.started:
            if turn.pending_ownership and turn.request_id == request_id:
                turn.pending_ownership = False
                self._claim_group_request(turn)
            return
        turn.request_id = request_id
        if turn.cancelled:
            turn.queued = queued and not turn.started
            self._cancel_request(turn)
            self._finish(turn, "cancelled")
        elif queued:
            self._mark_queued(turn, request_id)
        else:
            self._started(turn, request_id, self._observed_requests.get(turn.session_id))
            self._pump(turn.group_id, turn.topic_id)

    def _mark_queued(self, turn: Turn, queued_id: str) -> None:
        if turn.started or (turn.queued and turn.request_id == queued_id):
            return
        turn.queued = True
        turn.request_id = queued_id
        member = self.store.get_execution(turn.member_id, turn.instance_slot, topic_id=turn.topic_id)
        if member:
            self._ensure_reply(turn, member, "排队中")
        if turn.message_id is not None:
            self.store.update_message(turn.message_id, request_id=queued_id, tool_hint="排队中")
            self.app.message_changed(turn.group_id, turn.message_id)
        if turn.cancelled:
            self._cancel_request(turn)
            self._finish(turn, "cancelled")

    def _started(self, turn: Turn, request_id: str, original_request: str | None) -> None:
        if turn.started:
            return
        previous = self.turns.get(turn.key)
        if previous is not turn:
            if previous is not None:
                self.follow_ups[previous.sender] = previous
            self.follow_ups.pop(turn.sender, None)
            self.turns[turn.key] = turn
        # 启动快照或 running 更新可能没有原始 prompt。忙碌会话的插话先接收输出，
        # 未看到原请求或独立排队 ID 时，等宿主回执确认归属。
        turn.pending_ownership = (
            turn.submitting_follow_up and turn.delivery_mode == "steer" and not turn.queued
            and original_request is None and turn.session_id not in self._group_requests
        )
        turn.request_id = request_id
        turn.started = True
        turn.queued = False
        if not turn.pending_ownership and request_id not in (original_request, turn.steered_request_id):
            self._claim_group_request(turn)
        self._paused_queues.discard(turn.session_id)
        session = self.app.sessions.get(turn.session_id, {})
        member = self.store.get_execution(turn.member_id, turn.instance_slot, topic_id=turn.topic_id)
        runner = self.app.runners.get(member["runner_id"], {}) if member else {}
        model = session.get("model") or (member["model"] if member else None)
        options = turn.request_options
        turn.effective_thinking_level = (
            options.get("thinking_level") or session.get("thinking_level") or runner.get("default_thinking_level")
        )
        turn.effective_service_tier = (
            options.get("service_tier") or session.get("service_tier") or member_default_service_tier(runner, model)
        )
        if turn.session_id in self.host_queues:
            self.host_queues[turn.session_id] = [
                item for item in self.host_queues[turn.session_id] if item["id"] != request_id
            ]
        if turn.option_sync is not None:
            self._queued_option_writeback.pop(turn.session_id, None)
            if turn.option_sync:
                self._queued_option_writeback[turn.session_id] = turn.option_sync
        turn.started_at = turn.last_activity_at = self.app.clock()
        if self._has_control(turn.session_id):
            turn.paused_at = turn.started_at
        if member is not None:
            self._ensure_reply(turn, member)
        self._record_delivery(turn, member)
        if turn.delivery_mode == "steer":
            self.app.group_changed(turn.group_id)

    def _record_delivery(self, turn: Turn, member: dict | None, into: Turn | None = None) -> None:
        if turn.trigger_id is None:
            return
        if into is not None:
            into.image_sources = tuple(dict.fromkeys((*into.image_sources, *turn.image_sources)))
            self._record_activity(into)
        thinking_level = turn.thinking_level
        if member is not None and member["session_id"] == turn.session_id:
            session = self.app.sessions.get(turn.session_id, {})
            thinking_level = thinking_level or turn.maximum_thinking_level or session.get("thinking_level")
            cursor = max(member["last_seen_msg_id"], turn.next_cursor)
            changes = {"last_seen_msg_id": cursor}
            if turn.automatic:
                changes["delegated_thinking_level"] = (
                    turn.thinking_level if turn.thinking_level != turn.maximum_thinking_level else None
                )
            if turn.identity_prompt and turn.identity_prompt == self._identity_prompt(
                self.store.get_group(turn.group_id, turn.topic_id), member,
            ):
                changes.update(prompt_seeded=True, skip_history_restore=False)
                changes["identity_prompt_hash"] = sha256(turn.identity_prompt.encode()).hexdigest()
            self.store.update_execution(member, delivered=turn.delivered, **changes)
            if member["is_lead"]:
                for run_id, message_ids in turn.lead_deliveries.items():
                    run = self.store.get_run(run_id)
                    delivered = set(run["lead_delivered"])
                    if not delivered.issuperset(message_ids):
                        self.store.update_run(run_id, lead_delivered=sorted(delivered.union(message_ids)))
            ahead = self._seen_ahead.get(turn.key, set()).union(turn.delivered)
            ahead = {msg_id for msg_id in ahead if msg_id > cursor}
            if ahead:
                self._seen_ahead[turn.key] = ahead
            else:
                self._seen_ahead.pop(turn.key, None)
        if turn.message_id is not None:
            self.store.update_message(
                turn.message_id, request_id=turn.request_id, tool_hint=None, thinking_level=thinking_level,
            )
            self.app.message_changed(turn.group_id, turn.message_id)

    def _finish(self, turn: Turn, status: str, hint: str | None = None, *, pump: bool = True) -> None:
        if not self._owns_turn(turn):
            return
        if turn.message_id is not None:
            self.store.flush_message_deltas(turn.message_id)
        if turn.cancelled:
            status, hint = "cancelled", None
        if self.turns.get(turn.key) is turn:
            self.turns.pop(turn.key)
        else:
            self.follow_ups.pop(turn.sender)
        if turn.started:
            self._session_status_since[turn.session_id] = self.app.clock()
        member = self.store.get_execution(turn.member_id, turn.instance_slot, topic_id=turn.topic_id)
        if turn.trigger_id is None:
            if status == "completed" and turn.summary_text.strip() and member and member["session_id"] == turn.session_id:
                self.store.reset_member_session(
                    turn.member_id, turn.summary_text.strip(), turn.summary_until, turn.instance_slot, topic_id=turn.topic_id,
                )
                self._seen_ahead.pop(turn.key, None)
                self.app.sync_session_tags()
                self.app.toast("会话已重置", "success")
            elif status != "cancelled":
                self.app.toast(hint or "未能重置会话", "warning")
        else:
            if member:
                self._ensure_reply(turn, member)
            message = self.store.get_message(turn.message_id)
            mentions, targets = {}, []
            if status == "completed" and message is not None:
                members = self.store.list_members(turn.group_id, topic_id=turn.topic_id)
                mentions, targets = self._targets(message["content"], members, "member", member)
                if targets and (run := self.store.get_run(turn.run_id)) and run["status"] in OPEN_RUNS:
                    self._discard_posted_returns(turn, run)
                    self._enqueue_automatic(run, self._pending_entries(
                        {item["id"]: item for item in members}, targets, message["id"], automatic=True,
                        image_sources=turn.image_sources,
                    ))
            if message is not None:
                thinking_level = message["thinking_level"]
                if turn.started and thinking_level is None:
                    thinking_level = self.app.sessions.get(turn.session_id, {}).get("thinking_level")
                message = self.store.update_message(
                    turn.message_id, status=status, mentions=list(mentions), tool_hint=hint, thinking_level=thinking_level,
                )
            # 派单只看末段。通知、汇回和空回复判断则按整轮正文结算。
            results = []
            if status == "completed" and message is not None:
                if turn.has_steered_segments:
                    for msg_id in turn.segment_message_ids[:-1]:
                        previous = self.store.get_message(msg_id)
                        if not previous["hidden"] and previous["content"].strip():
                            results.append(previous)
                if message["content"].strip() or message["images"]:
                    results.append(message)
                if results and member and member["is_lead"]:
                    self.app.on_lead_message(turn.group_id, turn.topic_id, results[-1], member)
            if status == "failed":
                self._watchdog(turn, hint or "成员会话运行失败")
            elif (status == "completed" and message is not None and member and not member["is_lead"]
                  and not targets and (run := self.store.get_run(turn.run_id)) and run["status"] in OPEN_RUNS):
                if results:
                    if turn.automatic and not turn.delegated_via_post:
                        self.store.update_run(run["id"], return_results=[
                            *run["return_results"], *(result["id"] for result in results),
                        ])
                elif not turn.posted_to_group:
                    self._watchdog(turn, "成员完成轮次，但回复为空")
        if (turn.dispatch is not None and turn.dispatch.awaiting_host and not turn.started
                and not turn.submitting_follow_up and status in ("failed", "cancelled")):
            turn.dispatch.resolve(None, hint or "分派已取消")

        reset, turn.pending_reset = turn.pending_reset, None
        if (reset and status == "completed" and member and member["session_id"] == reset["session_id"]
                and (group := self.store.get_group(turn.group_id, turn.topic_id)) and not group["archived"]
                and self.store.get_topic(turn.topic_id)["status"] == "active"):
            self._clear_contexts(group, [member], reset["actor_name"], reset["reason"])
        if pump:
            self._pump(turn.group_id, turn.topic_id)
        self._flush_pending_option_sync(turn.session_id)
        self.app.group_changed(turn.group_id)

    def _return_to_lead(self, group: dict, run: dict) -> dict | None:
        unread_results = set(run["return_results"]).difference(run["lead_delivered"])
        if not unread_results:
            return None
        lead = self.store.get_member(group["lead_member_id"], topic_id=group["topic_id"])
        if lead is None:
            return None
        trigger_id = max(unread_results)
        target = {"member_id": lead["id"]}
        if lead["max_concurrency"] > 1:
            target["excluded_slots"] = []
        entry, = self._pending_entries({lead["id"]: lead}, [target], trigger_id, automatic=True)
        entry["auto_return"] = True
        # 入队时消费触发结果，实际交付另行记录。取消汇回后不会用同一批结果重复入队。
        return self.store.update_run(
            run["id"], pending_queue=[entry], auto_returns=run["auto_returns"] + 1, return_results=[],
        )

    def _watchdog(self, turn: Turn, reason: str) -> None:
        run = self.store.get_run(turn.run_id)
        group = self.store.get_group(turn.group_id, turn.topic_id)
        if (run and run["status"] not in OPEN_RUNS) or not group or group["archived"]:
            return
        member = self.store.get_member(turn.member_id, topic_id=turn.topic_id)
        lead = self.store.get_member(group["lead_member_id"], topic_id=group["topic_id"])
        name = execution_name(member, turn.instance_slot) if member else "已移除成员"
        if turn.instance_slot is not None:
            name = f"{name}（槽位 {turn.instance_slot}）"
        reason = f"{name}：{reason}。"
        if run is None:
            note = "请手动处理该轮会话。"
        elif lead is None:
            note = "群聊尚未指定 Lead，请手动处理。"
        elif lead["id"] == turn.member_id:
            note = "Lead 需要关注，请手动处理。"
        else:
            note = f"请 Lead {lead['display_name']} 判断是否继续接力。"
        message = self.store.append_message(
            turn.group_id, "system", "群聊看门狗", reason + note,
            relay_run_id=turn.run_id, reply_to_msg_id=turn.message_id, topic_id=turn.topic_id,
        )
        if run is None or lead is None or lead["id"] == turn.member_id:
            self.app.toast(reason + note, "warning")
        else:
            target = {"member_id": lead["id"]}
            if lead["max_concurrency"] > 1:
                target["excluded_slots"] = []
            entry, = self._pending_entries({lead["id"]: lead}, [target], message["id"], automatic=True)
            entry["watchdog"] = True
            self.store.update_run(
                run["id"], pending_queue=[*run["pending_queue"], entry], watchdog_wakeups=run["watchdog_wakeups"] + 1,
            )
        self.app.group_changed(turn.group_id)

    def _record_activity(self, turn: Turn) -> None:
        turn.last_activity_at = self.app.clock()
        turn.stalled_warned = False

    def record_session_activity(self, session_id: str, request_id: str | None = None) -> None:
        binding = self.store.session_bindings.get(session_id)
        if binding is None:
            return
        topic_id, member_id, slot = binding
        turn = self.turns.get(execution_key(member_id, slot, topic_id=topic_id))
        if (turn and turn.started and not turn.cancelled and turn.session_id == session_id
                and (request_id is None or turn.request_id == request_id)):
            self._record_activity(turn)

    def check_watchdog(self) -> None:
        now = self.app.clock()
        groups = set()
        rules = {}
        for turn in list(self.turns.values()):
            if (
                not turn.started or turn.cancelled or turn.stalled_warned
                or self._has_control(turn.session_id)
            ):
                continue
            key = "watchdog_tool_seconds" if turn.running_tools else "watchdog_idle_seconds"
            if turn.group_id not in rules:
                rules[turn.group_id] = self.store.get_group(turn.group_id)["rules"]
            if now - turn.last_activity_at < rules[turn.group_id].get(key, self.app.settings[key]):
                continue
            turn.stalled_warned = True
            reason = "模型长时间没有进展"
            if turn.running_tools:
                hint = next(reversed(turn.active_tools.values()), None) or next(reversed(turn.anonymous_tools), None)
                reason = "运行中的工具长时间没有进展" + (f"（{hint}）" if hint else "")
            self._watchdog(turn, reason)
            groups.add((turn.group_id, turn.topic_id))
        for group_id, topic_id in groups:
            self._pump(group_id, topic_id)

    def _cancel_expired_prompt(
        self, turn: Turn, request_id: str, queued: bool = False, *, from_prompt: bool = False,
    ) -> None:
        if turn.sender not in self._expired_prompts:
            return
        shares_original = not queued and request_id == turn.steered_request_id
        if from_prompt:
            active = self.turns.get(turn.key)
            shares_original |= request_id == self._observed_requests.get(turn.session_id) or (
                active is not None and active.started and active.session_id == turn.session_id
                and active.request_id == request_id
            )
            if not shares_original and turn.submitting_follow_up and turn.delivery_mode == "steer":
                # 尚未知道宿主是原地插话还是开启新轮，等待回执或独立排队 ID。
                turn.request_id = request_id
                return
        self._expired_prompts.pop(turn.sender)
        if not shares_original:
            turn.request_id = request_id
            turn.queued = queued
            self._cancel_request(turn)

    def _cancel_request(self, turn: Turn) -> None:
        request_id = turn.request_id
        if turn.queued:
            def removed(ok: bool, result: Any, error: Any) -> None:
                if not ok or not result["removed"]:
                    self.app.rpc("core.cancel_request", {"request_id": request_id})

            self.app.rpc("core.remove_queued", {
                "session_id": turn.session_id, "queued_id": request_id,
            }, removed)
        else:
            self.app.rpc("core.cancel_request", {"request_id": request_id})

    def queued_for_member(
        self, group_id: str, member_id: str, instance_slot: int | None = None, *, topic_id: str | None = None,
    ) -> list[dict]:
        member = self.store.get_member(member_id, topic_id=topic_id)
        if member is None or member["group_id"] != group_id:
            return []
        topic_id = member["topic_id"]
        entries = []
        pending = [
            entry for run in self.store.list_runs(group_id, OPEN_RUNS, topic_id=topic_id) for entry in run["pending_queue"]
            if entry["member_id"] == member_id
        ]
        queued_turns = [turn for turn in self._all_turns() if turn.member_id == member_id and turn.topic_id == topic_id and turn.pending_queue]
        slots = [instance_slot] if instance_slot is not None or member["max_concurrency"] == 1 else range(
            1, member["max_concurrency"] + 1,
        )
        for slot in slots:
            target = execution_name(member, slot)
            execution = self.store.get_execution(member_id, slot, topic_id=topic_id)
            turns = [turn for turn in queued_turns if turn.instance_slot == slot]
            tracked = {turn.request_id: turn for turn in turns if turn.queued}
            session_id = execution["session_id"] if execution else None
            host_items = {item["id"]: item for item in self.host_queues.get(session_id, ())}
            for queue_id in dict.fromkeys([*host_items, *tracked]):
                turn = tracked.get(queue_id)
                host_item = host_items.get(queue_id, {})
                entries.append({
                    "queued_id": turn.entry_id if turn else queue_id, "host_queued_id": queue_id,
                    "instance_slot": slot, "target": target, "trigger_msg_id": turn.trigger_id if turn else None,
                    "paused": self._queue_paused(session_id), "session_id": session_id,
                    "host_text": host_item.get("text", ""), "host_image_count": host_item.get("image_count", 0),
                })
            for turn in turns:
                if not turn.queued:
                    entries.append({
                        "queued_id": turn.entry_id, "host_queued_id": None,
                        "instance_slot": slot, "target": target, "trigger_msg_id": turn.trigger_id,
                    })
            for entry in pending:
                if self._queue_slot(member, entry) == slot:
                    entries.append({
                        "queued_id": entry.get("id"), "host_queued_id": None, "instance_slot": slot,
                        "target": target, "trigger_msg_id": entry["msg_id"],
                    })
        return entries

    def resume_queue(self, group_id: str, session_id: str, *, topic_id: str | None = None) -> None:
        topic_id = self.store.get_group(group_id, topic_id)["topic_id"]
        if (session_id not in self.store.active_group_session_ids(group_id, topic_id=topic_id)
                or not self._queue_paused(session_id) or not self.host_queues.get(session_id)):
            return

        def resumed(ok: bool, result: Any, error: Any) -> None:
            if not ok:
                self.app.toast(_error_hint(error, "继续排队失败"), "warning")

        token = object()
        self._pending_queue_resumes[session_id] = token

        def take_resume():
            if self._pending_queue_resumes.get(session_id) is not token:
                return False
            self._pending_queue_resumes.pop(session_id)
            return True

        def start():
            if not take_resume():
                return
            topic = self.store.get_topic(topic_id)
            group = self.store.get_group(group_id)
            if (topic and topic["status"] == "active" and group and not group["archived"]
                    and session_id in self.store.active_group_session_ids(group_id, topic_id=topic_id)
                    and self._queue_paused(session_id) and self.host_queues.get(session_id)):
                self.app.rpc("core.resume_queue", {"session_id": session_id}, resumed)

        self.sync_session_options(session_id, start, lambda _hint: take_resume())

    def cancel_queued(self, group_id: str, queued_id: str, *, topic_id: str | None = None) -> bool:
        topic_id = self.store.get_group(group_id, topic_id)["topic_id"]
        if not queued_id:
            return False
        for run in self.store.list_runs(group_id, OPEN_RUNS, topic_id=topic_id):
            pending = [entry for entry in run["pending_queue"] if entry.get("id") != queued_id]
            if pending != run["pending_queue"]:
                self.store.update_run(run["id"], pending_queue=pending)
                self._pump(group_id, topic_id)
                self.app.group_changed(group_id)
                return True
        for turn in self._all_turns():
            if turn.topic_id != topic_id or not turn.pending_queue:
                continue
            if turn.entry_id == queued_id:
                if turn.queued:
                    def removed(ok: bool, result: Any, error: Any) -> None:
                        if ok and result["removed"] and not turn.started:
                            self._finish(turn, "cancelled")
                        elif not ok:
                            self.app.toast(_error_hint(error, "取消排队失败"), "warning")

                    self.app.rpc("core.remove_queued", {
                        "session_id": turn.session_id, "queued_id": turn.request_id,
                    }, removed)
                else:
                    self._cancel_turn(turn)
                    self._pump(group_id, topic_id)
                return True
        for session_id in self.store.active_group_session_ids(group_id, topic_id=topic_id):
            for entry in self.host_queues.get(session_id, ()):
                if entry["id"] == queued_id:
                    self.app.rpc("core.remove_queued", {"session_id": session_id, "queued_id": queued_id})
                    return True
        return False

    def _cancel_turn(self, turn: Turn) -> None:
        if turn.cancelled:
            return
        turn.cancelled = True
        if turn.waiting_for_options:
            self._finish(turn, "cancelled", pump=False)
        elif turn.request_id is not None:
            self._cancel_request(turn)
            self._finish(turn, "cancelled", pump=False)
        elif turn.message_id is not None:
            self.store.update_message(turn.message_id, status="cancelled", tool_hint=None)

    def remove_member(self, group_id, member, force, done):
        member_id = member["id"]
        if member_id in self.removing_members:
            raise ValueError("成员正在移除")
        executions = self.group_executions(group_id, [member], all_topics=True, include_unused=True)
        turns = [turn for turn in self._all_turns() if turn.member_id == member_id]
        pending = any(entry["member_id"] == member_id for run in self.store.list_runs(group_id, OPEN_RUNS)
                      for entry in run["pending_queue"])
        if not force and (turns or pending or any(
            self.member_state(item, live=True)["status"] != "idle" for item in executions
        )):
            raise ValueError("成员仍在运行、排队或等待处理")

        def finish(ok):
            self.removing_members.pop(member_id, None)
            deferred = self.deferred_dispatches.pop(member_id, ())
            if ok and self.store.get_member(member_id):
                for turn in list(self._all_turns()):
                    if turn.member_id == member_id:
                        turn.cancelled = True
                        self._finish(turn, "cancelled", pump=False)
                for item in executions:
                    self._pending_queue_resumes.pop(item["session_id"], None)
                self.store.remove_member(member_id)
                self.app.clean_avatars()
                self.member_changed(member_id, group_id)
                self.app.sync_session_tags()
                self.app.group_changed(group_id)
                done(True)
            else:
                for resume in deferred:
                    resume()
                done(False)

        # 等待正在提交的指令拿到请求 ID，避免漏停刚开始的轮次。
        def cancel():
            active = [turn for turn in self._all_turns() if turn.member_id == member_id]
            if any(turn.session_id is None or turn.submitting_prompt or turn.submitting_follow_up for turn in active):
                return
            self.removing_members[member_id] = None
            requests = {turn.request_id for turn in active if turn.request_id and not turn.queued}
            queue = {(turn.session_id, turn.request_id) for turn in active if turn.queued}
            sessions = set()
            for item in self.group_executions(group_id, [member], all_topics=True):
                sid = item["session_id"]
                queue.update((sid, entry["id"]) for entry in self.host_queues.get(sid, ()))
                if sid and (self._has_control(sid) or self.app.sessions.get(sid, {}).get("status") == "running") and not any(
                    turn.session_id == sid and turn.request_id in requests for turn in active
                ):
                    sessions.add(sid)
            calls = [
                *(("core.remove_queued", {"session_id": sid, "queued_id": qid}, "removed") for sid, qid in queue),
                *(("core.cancel_request", {"request_id": rid}, "cancelled") for rid in requests),
                *(("core.cancel_session", {"session_id": sid}, "cancelled") for sid in sessions),
            ]
            remaining = len(calls)
            if not remaining:
                finish(True)
                return
            confirmed = True

            def acknowledged(ok, result, error, field):
                nonlocal remaining, confirmed
                confirmed = confirmed and ok and (result or {}).get(field) is True
                remaining -= 1
                if not remaining:
                    finish(confirmed)

            for method, params, field in calls:
                self.app.rpc(method, params, lambda ok, result, error, field=field:
                             acknowledged(ok, result, error, field))

        if force:
            self.deferred_dispatches[member_id] = []
            self.removing_members[member_id] = cancel
            cancel()
        else:
            finish(True)

    def stop_member(
        self, group_id: str, member_id: str, instance_slot: int | None = None, *, topic_id: str | None = None,
    ) -> None:
        member = self.store.get_member(member_id, topic_id=topic_id)
        if member is None or member["group_id"] != group_id:
            return

        topic_id = member["topic_id"]
        for run in self.store.list_runs(group_id, OPEN_RUNS, topic_id=topic_id):
            pending = []
            for entry in run["pending_queue"]:
                if entry["member_id"] != member_id:
                    pending.append(entry)
                elif instance_slot is not None:
                    if "excluded_slots" in entry:
                        excluded = {*entry["excluded_slots"], instance_slot}
                        if any(slot not in excluded for slot in range(1, member["max_concurrency"] + 1)):
                            pending.append({**entry, "excluded_slots": sorted(excluded)})
                    elif (entry.get("instance_slot") or 1) != instance_slot:
                        pending.append(entry)
            if pending != run["pending_queue"]:
                self.store.update_run(run["id"], pending_queue=pending)

        for execution in self.group_executions(group_id, [member], topic_id=topic_id):
            slot = execution.get("instance_slot")
            if instance_slot is not None and slot != instance_slot:
                continue
            session_id = execution["session_id"]
            self._pending_queue_resumes.pop(session_id, None)
            turns = [turn for turn in self._all_turns() if turn.key == execution_key(member_id, slot, topic_id=topic_id)]
            for entry in self.host_queues.get(session_id, ()):
                if all(turn.request_id != entry["id"] for turn in turns):
                    self.app.rpc("core.remove_queued", {"session_id": session_id, "queued_id": entry["id"]})
            for turn in sorted(turns, key=lambda item: item.started):
                self._cancel_turn(turn)
            if session_id and not any(turn.started for turn in turns) and (
                self.app.sessions.get(session_id, {}).get("status") == "running" or self._has_control(session_id)
            ):
                self.app.rpc("core.cancel_session", {"session_id": session_id})

        self._pump(group_id, topic_id)
        self.app.group_changed(group_id)

    def stop(self, group_id: str, run_id: str | None = None, *, topic_id: str | None = None) -> int:
        topic_id = self.store.get_group(group_id, topic_id)["topic_id"]
        runs = [run for run in self.store.list_runs(group_id, OPEN_RUNS, topic_id=topic_id)
                if run_id is None or run["id"] == run_id]
        stopped = {run["id"] for run in runs}
        for run in runs:
            self.store.update_run(run["id"], status="stopped", pending_queue=[])
        turns = [turn for turn in self._all_turns() if turn.topic_id == topic_id]
        for turn in sorted(turns, key=lambda item: item.started):
            if run_id is None or turn.run_id in stopped:
                self._pending_queue_resumes.pop(turn.session_id, None)
                self._cancel_turn(turn)
        if run_id is None:
            for execution in self.group_executions(group_id, topic_id=topic_id):
                session_id = execution["session_id"]
                self._pending_queue_resumes.pop(session_id, None)
                session_turns = [turn for turn in turns if turn.session_id == session_id]
                for entry in self.host_queues.get(session_id, ()):
                    if all(turn.request_id != entry["id"] for turn in session_turns):
                        self.app.rpc("core.remove_queued", {"session_id": session_id, "queued_id": entry["id"]})
                if session_id and not any(turn.started for turn in session_turns) and (
                    self.app.sessions.get(session_id, {}).get("status") == "running" or self._has_control(session_id)
                ):
                    self.app.rpc("core.cancel_session", {"session_id": session_id})
        self._pump(group_id, topic_id)
        self.app.group_changed(group_id)
        return len(stopped)

    def reset_member_context(
        self, group_id: str, member_id: str, instance_slot: int | None = None, *,
        topic_id=None, caller_session_id=None, actor_name="", reason="",
    ) -> dict:
        group = self.store.get_group(group_id, topic_id)
        if not group or group["archived"]:
            raise ValueError("群聊不存在或已归档，不能重置上下文")
        topic_id = group["topic_id"]
        if self.store.get_topic(topic_id)["status"] != "active":
            raise ValueError("已归档话题不能重置上下文")
        member = self.store.get_member(member_id, topic_id=topic_id)
        if not member or member["group_id"] != group_id:
            raise ValueError("在群聊中未找到该成员")
        targets = self.group_executions(group_id, [member], include_unused=True, topic_id=topic_id)
        if instance_slot is not None:
            targets = [item for item in targets if item.get("instance_slot") == instance_slot]
            if not targets:
                raise ValueError("成员实例槽位不可用")

        bound, skipped = [], []
        result = {"topic_id": topic_id, "target": execution_name(member, instance_slot),
                  "reset": False, "scheduled": False, "reset_targets": [], "skipped_targets": skipped}
        for item in targets:
            slot, sid = item.get("instance_slot"), item["session_id"]
            name = execution_name(item, slot)
            key = execution_key(member_id, slot, topic_id=topic_id)
            turn = self.turns.get(key)
            state = self.member_state(item, live=True)
            blocked = (self.host_queues.get(sid) or self._has_control(sid) or state["queued_count"]
                       or any(other.key == key for other in self.follow_ups.values()))
            if (len(targets) == 1 and member["is_lead"] and sid and sid == caller_session_id
                    and turn and turn.trigger_id is not None and turn.session_id == sid
                    and not turn.cancelled and not turn.queued and not blocked):
                turn.pending_reset = dict(session_id=sid, actor_name=actor_name, reason=reason)
                return {**result, "scheduled": True, "when": "after_turn"}
            if turn or blocked or state["status"] != "idle":
                raise ValueError(f"{name} 忙碌，正在运行、排队或等待处理，未重置任何会话")
            if sid:
                bound.append(item)
            else:
                skipped.append(name)
        if bound:
            result["reset_targets"] = self._clear_contexts(group, bound, actor_name, reason)
            result["reset"] = True
            self.app.group_changed(group_id)
        return result

    def _clear_contexts(self, group, members, actor_name, reason):
        group_id, topic_id = group["id"], group["topic_id"]
        newest = self.store.latest_message_id(topic_id)
        targets, names = [], []
        for member in members:
            mid, slot = member["id"], member.get("instance_slot")
            safe = max(member["last_seen_msg_id"], group["summary_until_msg_id"],
                       self.store.context_watermark(group_id, mid, newest, slot, topic_id=topic_id))
            targets.append((mid, slot, safe))
            names.append(execution_name(member, slot))
        self.store.clear_member_sessions(group_id, topic_id, targets)
        for member in members:
            sid = member["session_id"]
            self._seen_ahead.pop(execution_key(member["id"], member.get("instance_slot"), topic_id=topic_id), None)
            self._pending_option_sync.pop(sid, None)
            self._option_waiters.pop(sid, None)
            self._queued_option_writeback.pop(sid, None)
            self.app.forget_session_unread(sid)
        notice = f"{actor_name or '系统'} 重置了 {'、'.join(names)} 的上下文"
        self.store.append_message(group_id, "system", "上下文重置", notice + (f"（{reason}）" if reason else ""),
                                  topic_id=topic_id)
        self.app.sync_session_tags()
        return names

    def reset_member(
        self, member_id: str, instance_slot: int | None = None, *, topic_id: str | None = None,
    ) -> None:
        member = self.store.get_execution(member_id, instance_slot, topic_id=topic_id)
        if member is None or not member["session_id"]:
            self.app.toast("成员还没有会话")
            return
        if self.member_state(member)["status"] != "idle":
            self.app.toast("请等待成员会话当前轮次结束", "warning")
            return
        topic_id = member["topic_id"]
        group = self.store.get_group(member["group_id"], topic_id)
        if group["archived"] or self.store.get_topic(topic_id)["status"] != "active":
            return
        cursor = group["summary_until_msg_id"]
        messages = self.store.context_messages(group["id"], "", cursor, topic_id=topic_id)
        newest = max((message["id"] for message in messages), default=cursor)
        safe = max(cursor, self.store.context_watermark(group["id"], "", newest, topic_id=topic_id))
        turn = Turn(member_id, group["id"], member["session_id"], topic_id, summary_until=safe, instance_slot=instance_slot)
        self.turns[turn.key] = turn
        messages = [message for message in messages if message["id"] <= safe]
        self._submit(turn, build_summary_prompt(group, messages), member, messages)
        self.app.group_changed(group["id"])

    def respond_approval(self, session_id: str, approval_id: str, option_id: str | None) -> None:
        self.respond_control("approval", session_id, approval_id, {"option_id": option_id})

    def answer_question(self, session_id: str, question_id: str, answers: list[dict] | None) -> None:
        self.respond_control("question", session_id, question_id, {"answers": answers})

    def respond_control(self, kind: str, session_id: str, control_id: str, data: dict, done=None) -> None:
        controls = self.approvals if kind == "approval" else self.questions
        control = controls.get(session_id)
        id_field = f"{kind}_id"
        if control is None or control[id_field] != control_id:
            raise ValueError("控制卡已失效")
        key = (kind, session_id, control_id)
        if key in self.pending_controls:
            raise ValueError("该控制卡正在提交")
        self.pending_controls.add(key)

        def responded(ok: bool, result: Any, error: Any) -> None:
            self.pending_controls.discard(key)
            ok = ok and (result or {}).get("ok", True)
            if ok and controls.get(session_id) is control:
                self._control_updated(kind, session_id, None, emit_event=False)
            if done:
                done(ok)
            elif not ok:
                self.app.toast("提交失败，请检查原会话中的待处理请求", "warning")

        method = "core.respond_approval" if kind == "approval" else "core.answer_question"
        self.app.rpc(method, {"session_id": session_id, id_field: control_id, **data}, responded)

    def _clear_emitted_controls(self, session_id: str, kind: str | None = None) -> None:
        self._emitted_controls = {
            item for item in self._emitted_controls
            if item[0] != session_id or (kind is not None and item[1] != kind)
        }

    def _emit_control_required(self, kind: str, session_id: str, member: dict, control: dict) -> None:
        group = self.store.get_group(member["group_id"], member["topic_id"])
        topic = self.store.get_topic(member["topic_id"])
        if not group or group["archived"] or not topic or topic["status"] != "active":
            return

        def truncate(value: Any, limit: int) -> str:
            text = str(value or "").strip()
            return text if len(text) <= limit else text[:max(0, limit - 1)].rstrip() + "…"

        control_id = str(control[f"{kind}_id"])
        if kind == "approval":
            title = truncate(control.get("title") or control.get("message") or "待审批", 200)
            summary = truncate(control.get("detail") or control.get("message") or "", 500)
            options = [
                {
                    "id": str(opt.get("id") or ""),
                    "label": truncate(opt.get("label") or opt.get("id") or "", 120),
                }
                for opt in (control.get("options") or ())[:20]
                if opt.get("id") is not None
            ]
        else:
            questions = control.get("questions") or ()
            title = truncate(control.get("title") or ("待回答" if questions else "待处理提问"), 200)
            summary_source = control.get("message") or (questions[0].get("prompt") if questions else "")
            summary = truncate(summary_source, 500)
            if len(questions) == 1:
                options = [
                    {
                        "id": str(opt.get("value") if opt.get("value") is not None else (opt.get("id") or "")),
                        "label": truncate(opt.get("label") or opt.get("value") or opt.get("id") or "", 120),
                    }
                    for opt in (questions[0].get("options") or ())[:20]
                ]
            else:
                options = [
                    truncate(question.get("prompt") or question.get("id") or "", 120)
                    for question in questions[:20]
                ]
        payload = {
            "group_id": group["id"],
            "group_name": group["name"],
            "topic_id": topic["id"],
            "topic_title": topic["title"],
            "control_type": kind,
            "control_id": control_id,
            "session_id": session_id,
            "member_id": member["id"],
            "member_name": execution_name(member, member.get("instance_slot")),
            "title": title,
            "summary": summary,
            "options": options,
        }
        mcp.emit_event(
            self.app, "control_required", payload,
            event_id=f"control_required:{kind}:{session_id}:{control_id}",
        )

    def _control_updated(self, kind: str, session_id: str, control: dict | None, emit_event: bool = True) -> None:
        member = self.store.member_for_session(session_id)
        if member is None:
            return
        if kind in self._controls_since_init:
            self._controls_since_init[kind].add(session_id)
        had_control = self._has_control(session_id)
        controls = self.approvals if kind == "approval" else self.questions
        id_field = f"{kind}_id"
        previous = controls.get(session_id)
        previous_id = previous.get(id_field) if previous else None
        new_id = control.get(id_field) if control else None
        if previous != control and (owner := self._group_requests.get(session_id)):
            group_id, request_id = owner
            handled = (
                previous is not None and previous["request_id"] == request_id
                and (control is None or previous_id != new_id)
            )
            if handled or (control is not None and control["request_id"] == request_id):
                self.app.track_session_unread(group_id, session_id, request_id, read_if_visible=handled)
        if previous_id and previous_id != new_id:
            self._emitted_controls.discard((session_id, kind, str(previous_id)))
        if control:
            controls[session_id] = control
            if new_id is not None:
                dedup_key = (session_id, kind, str(new_id))
                is_new = dedup_key not in self._emitted_controls
                self._emitted_controls.add(dedup_key)
                if emit_event and is_new:
                    self._emit_control_required(kind, session_id, member, control)
        else:
            controls.pop(session_id, None)
            self._clear_emitted_controls(session_id, kind)
        has_control = self._has_control(session_id)
        # 终态可能先于最后一张控制卡关闭。只清理仍由该群聊请求追踪的未读。
        if (previous and previous.get("request_id") and not has_control and not member["is_lead"]
                and session_id not in self._group_requests):
            self.app.clear_session_unread(
                member["group_id"], session_id, topic_id=member["topic_id"], expected_request_id=previous["request_id"],
            )
        turn = self.turns.get(execution_key(member["id"], member.get("instance_slot"), topic_id=member["topic_id"]))
        if turn and turn.started and had_control != has_control:
            now = self.app.clock()
            if has_control:
                turn.paused_at = now
            elif turn.paused_at is not None:
                if turn.stalled_warned:
                    turn.last_activity_at = now
                else:
                    turn.last_activity_at += now - max(turn.paused_at, turn.last_activity_at)
                turn.paused_at = None
                turn.stalled_warned = False
        self._pump(member["group_id"], member["topic_id"])
        self.app.group_changed(member["group_id"])

    def _queue_updated(self, session_id: str, queued: list[dict]) -> None:
        for item in queued:
            expired = self._expired_prompts.get(item["sender"])
            if expired is not None and expired.session_id == session_id:
                self._cancel_expired_prompt(expired, item["id"], queued=True)
        member = self.store.member_for_session(session_id)
        if member is None:
            return
        previous_ids = {item["id"] for item in self.host_queues.get(session_id, ())}
        self.host_queues[session_id] = [{
            "id": item["id"], "sender": item["sender"],
            "text": item.get("text", ""), "image_count": len(item.get("images") or ()),
            **{key: item[key] for key in TURN_OPTION_FIELDS if item.get(key) is not None},
        } for item in queued]
        if not queued:
            self._paused_queues.discard(session_id)
        removed_ids = previous_ids - {item["id"] for item in queued}
        by_sender = {item["sender"]: item for item in self.host_queues[session_id]}
        for turn in list(self._all_turns()):
            if turn.session_id != session_id or turn.started:
                continue
            if item := by_sender.get(turn.sender):
                turn.queued_options = {key: item[key] for key in TURN_OPTION_FIELDS if key in item}
                self._mark_queued(turn, item["id"])
            elif turn.queued and turn.request_id in removed_ids:
                # RPC 回执可能早于新增队列事件。只清理宿主快照确认过、尚未启动的消失项。
                # 正常出队先收到启动的 prompt。
                self._finish(turn, "cancelled", pump=False)
        self._pump(member["group_id"], member["topic_id"])
        self.app.group_changed(member["group_id"])

    def handle_event(self, event: str, params: dict) -> None:
        if event == "core.session_activity":
            self.record_session_activity(params["session_id"], params["request_id"])
        elif event == "core.session_event":
            self._session_event(params["event"])
        elif event in ("core.approval_updated", "core.question_updated"):
            kind = "approval" if event == "core.approval_updated" else "question"
            self._control_updated(kind, params["session_id"], params[kind], emit_event=True)
        elif event == "core.usage_updated":
            session_id = params["session_id"]
            prev_usage = self.usages.get(session_id)
            if prev_usage is None:
                prev_usage = self.app.sessions.get(session_id, {}).get("usage")
            new_usage = params["usage"]
            self.usages[session_id] = new_usage
            member = self.store.member_for_session(session_id)
            if member:
                self.record_session_activity(session_id)
                if _usage_context_pair(prev_usage) != _usage_context_pair(new_usage):
                    getattr(self.app, "member_usage_changed", self.app.group_changed)(member["group_id"])
        elif event == "core.queue_updated":
            self._queue_updated(params["session_id"], params["queued"])
        elif event == "core.session_updated":
            snapshot = params["session"]
            session_id = snapshot["id"]
            member = self.store.member_for_session(session_id)
            idle = snapshot["status"] != "running"
            if idle and session_id in self._syncing_session_options:
                self._idle_during_option_sync.add(session_id)
            if member:
                self._terminal_sessions.discard(session_id)
                if session_id not in self._group_requests:
                    if idle:
                        self._observed_requests.pop(session_id, None)
                    elif session_id not in self._running_sessions:
                        self.app.forget_session_unread(session_id)
                if idle and self.host_queues.get(session_id):
                    self._paused_queues.add(session_id)
                else:
                    self._paused_queues.discard(session_id)
                turn = self.turns.get(execution_key(member["id"], member.get("instance_slot"), topic_id=member["topic_id"]))
                if not idle and turn and turn.started:
                    if "thinking_level" not in turn.request_options and snapshot.get("thinking_level"):
                        turn.effective_thinking_level = snapshot["thinking_level"]
                    if "service_tier" not in turn.request_options and snapshot.get("service_tier"):
                        turn.effective_service_tier = snapshot["service_tier"]
                status_changed = idle == (session_id in self._running_sessions)
                if status_changed:
                    self._session_status_since[session_id] = self.app.clock()
                    if idle:
                        self._running_sessions.discard(session_id)
                    else:
                        self._running_sessions.add(session_id)
                if idle:
                    self._flush_pending_option_sync(session_id)
                    self._pump(member["group_id"], member["topic_id"])
                prev_key = self._session_ui_state.get(session_id)
                new_key = (
                    snapshot.get("status"),
                    snapshot.get("model"),
                    snapshot.get("runner_id"),
                    snapshot.get("permission_mode"),
                    snapshot.get("thinking_level"),
                    snapshot.get("service_tier"),
                    snapshot.get("error"),
                )
                prev_usage = self.usages.get(session_id)
                new_usage = snapshot.get("usage")
                prev_ctx = _usage_context_pair(prev_usage)
                cur_ctx = _usage_context_pair(prev_usage if prev_usage is not None else new_usage)
                self._session_ui_state[session_id] = new_key
                if status_changed or prev_key is None or new_key != prev_key:
                    self.app.group_changed(member["group_id"])
                elif prev_usage is None and new_usage is not None and prev_ctx != cur_ctx:
                    self.usages[session_id] = new_usage
                    getattr(self.app, "member_usage_changed", self.app.group_changed)(member["group_id"])
        elif event == "core.session_deleted":
            session_id = params["session_id"]
            self.usages.pop(session_id, None)
            self._session_ui_state.pop(session_id, None)
            self.host_queues.pop(session_id, None)
            self._observed_requests.pop(session_id, None)
            self._group_requests.pop(session_id, None)
            self._paused_queues.discard(session_id)
            self._running_sessions.discard(session_id)
            self._terminal_sessions.discard(session_id)
            self._session_status_since.pop(session_id, None)
            self.approvals.pop(session_id, None)
            self.questions.pop(session_id, None)
            self._clear_emitted_controls(session_id)
            self._pending_option_sync.pop(session_id, None)
            self._idle_during_option_sync.discard(session_id)
            self._pending_queue_resumes.pop(session_id, None)
            self._option_waiters.pop(session_id, None)
            self._queued_option_writeback.pop(session_id, None)
            for sender, turn in list(self._expired_prompts.items()):
                if turn.session_id == session_id:
                    self._expired_prompts.pop(sender)
            member = self.store.member_for_session(session_id)
            if member:
                self.store.update_execution(member, session_id=None, last_seen_msg_id=0)
                key = execution_key(member["id"], member.get("instance_slot"), topic_id=member["topic_id"])
                self._seen_ahead.pop(key, None)
                self.app.sync_session_tags()
                for turn in list(self._all_turns()):
                    if turn.session_id == session_id:
                        self._finish(turn, "failed", _error_hint(params, "成员会话已删除"), pump=False)
                self._pump(member["group_id"], member["topic_id"])
                self.app.group_changed(member["group_id"])
        elif event == "core.request_persistence_failed":
            session_id = params["session_id"]
            request_id = params["request_id"]
            if self._observed_requests.get(session_id) == request_id:
                self._observed_requests.pop(session_id)
            member = self.store.member_for_session(session_id)
            if member is None:
                return
            self._read_group_result(session_id, request_id)
            active = self.turns.get(execution_key(member["id"], member.get("instance_slot"), topic_id=member["topic_id"]))
            if active is None or not active.started or active.request_id == request_id:
                # 内核已经释放活跃请求，保存失败使原会话快照可能仍停留在 running。
                if session := self.app.sessions.get(session_id):
                    session["status"] = "failed"
                if session_id in self._syncing_session_options:
                    self._idle_during_option_sync.add(session_id)
                self._running_sessions.discard(session_id)
                self._terminal_sessions.discard(session_id)
                self._session_status_since[session_id] = self.app.clock()
                if self.host_queues.get(session_id):
                    self._paused_queues.add(session_id)
            for turn in self._all_turns():
                if turn.session_id == session_id and turn.request_id == request_id:
                    self._finish(turn, "failed", _error_hint(params, "会话结果保存失败"), pump=False)
                    break
            self._pump(member["group_id"], member["topic_id"])
            self.app.group_changed(member["group_id"])
        elif event == "core.queue_start_failed":
            session_id = params["session_id"]
            self._paused_queues.add(session_id)
            queue = self.host_queues.get(session_id)
            head_id = queue[0]["id"] if queue else None
            for turn in self._all_turns():
                if turn.session_id == session_id and turn.queued and (head_id is None or turn.request_id == head_id):
                    self._cancel_request(turn)
                    self._finish(turn, "failed", _error_hint(params, "会话队列启动失败"))
                    break

    def _read_group_result(self, session_id: str, request_id: str) -> None:
        if (owner := self._group_requests.get(session_id)) and owner[1] == request_id:
            self._group_requests.pop(session_id)
            self.app.sync_session_notifications()
            member = self.store.member_for_session(session_id)
            clear = member is not None and not member["is_lead"] and not self._has_control(session_id)
            self.app.track_session_unread(owner[0], session_id, request_id, read_if_visible=not clear)
            if clear:
                self.app.clear_session_unread(owner[0], session_id, topic_id=member["topic_id"], only_visible=False)

    def _split_segment(self, turn: Turn, submitted: Turn | None) -> None:
        old_id = turn.message_id
        empty = not turn.segment_has_visible_output
        turn.message_id = self.store.split_steer_segment(
            old_id, turn.segment_index, is_empty=empty,
            reply_to_msg_id=submitted.trigger_id if submitted else None,
            directed_name=submitted.directed_name if submitted else None,
            directed_start=submitted.directed_start if submitted else None,
        )
        turn.segment_index += 1
        turn.segment_message_ids.append(turn.message_id)
        turn.has_steered_segments = True
        turn.segment_has_visible_output = False
        self._record_activity(turn)
        if empty:
            self.app.redirect_hidden_message(turn.group_id, turn.topic_id, old_id, turn.message_id)
        self.app.group_changed(turn.group_id)

    def _session_event(self, event: dict) -> None:
        session_id = event["session_id"]
        kind = event["kind"]
        event_type = kind["type"]
        request_id = event["request_id"]
        terminal = event_type in ("completed", "failed", "cancelled")
        if request_id is None:
            return
        if event_type == "prompt":
            self._terminal_sessions.discard(session_id)
            self._paused_queues.discard(session_id)
            sender = kind["sender"]
            expired = self._expired_prompts.get(sender)
            if expired is not None and expired.session_id == session_id:
                self._cancel_expired_prompt(expired, request_id, from_prompt=True)
                active = self.turns.get(expired.key)
                if (active and active.session_id == session_id and active.request_id == request_id
                        and active.segment_reliable and active.message_id is not None):
                    self._split_segment(active, expired)
                return
        binding = self.store.session_bindings.get(session_id)
        if binding is None:
            if event_type == "prompt":
                if self._group_requests.pop(session_id, None):
                    self.app.sync_session_notifications()
                self.app.forget_session_unread(session_id)
            return
        topic_id, member_id, slot = binding
        turn = self.turns.get(execution_key(member_id, slot, topic_id=topic_id))
        if event_type == "prompt":
            original_request = self._observed_requests.get(session_id)
            self._observed_requests[session_id] = request_id
            submitted = turn if turn is not None and turn.sender == sender else self.follow_ups.get(sender)
            # send_prompt 回执可能先到。原发送者的首条 Prompt 只是确认第 0 段。
            if (turn and turn.segment_reliable and turn.session_id == session_id and turn.request_id == request_id
                    and turn.message_id is not None and (submitted is not turn or original_request == request_id)):
                self._split_segment(turn, submitted if submitted is not turn else None)
            if submitted is None or submitted.session_id != session_id:
                owner = self._group_requests.get(session_id)
                if owner is not None and owner[1] == request_id:
                    # 指挥台原生插话可以沿用当前群聊轮次，后续输出仍归入群聊。
                    self.app.track_session_unread(owner[0], session_id, request_id, read_if_visible=False)
                else:
                    self._group_requests.pop(session_id, None)
                    self.app.forget_session_unread(session_id)
                self.app.sync_session_notifications()
                return
            if turn is not None and turn is not submitted and turn.started and turn.request_id == request_id:
                # 原生插话沿用原 Turn，只结算追问的投递。
                self.follow_ups.pop(submitted.sender)
                if not submitted.cancelled:
                    member = self.store.get_execution(member_id, slot, topic_id=topic_id)
                    self._record_delivery(submitted, member, into=turn)
                    if self._group_requests.get(session_id) == (turn.group_id, request_id):
                        self.app.sync_session_notifications()
                        self.app.track_session_unread(turn.group_id, session_id, request_id, read_if_visible=False)
                    if submitted.dispatch is not None and submitted.dispatch.awaiting_host:
                        submitted.dispatch.resolve("steered")
                self._pump(turn.group_id, turn.topic_id)
                self.app.group_changed(turn.group_id)
            elif submitted.cancelled:
                submitted.request_id = request_id
                submitted.queued = False
                self._cancel_request(submitted)
                self._finish(submitted, "cancelled")
            else:
                delivery = (
                    "steered" if request_id in (original_request, submitted.steered_request_id)
                    and not submitted.started and submitted.delivery_mode == "steer" else "started"
                )
                self._started(submitted, request_id, original_request)
                if not submitted.pending_ownership and submitted.dispatch is not None and submitted.dispatch.awaiting_host:
                    submitted.dispatch.resolve(delivery)
                self._pump(submitted.group_id, submitted.topic_id)
            return
        if terminal:
            self._read_group_result(session_id, request_id)
            self._terminal_sessions.add(session_id)
            if session_id in self._syncing_session_options:
                self._idle_during_option_sync.add(session_id)
            if self._observed_requests.get(session_id) == request_id:
                self._observed_requests.pop(session_id)
        if (turn is None or turn.session_id != session_id or turn.cancelled
                or not turn.started or turn.request_id != request_id):
            return

        if (event_type == "tool_call" or (event_type == "plan" and kind["entries"])
                or (event_type in ("assistant_delta", "thought_delta") and kind["text"].strip())):
            turn.segment_has_visible_output = True
        if event_type == "tool_call":
            tool_name = " ".join(kind["tool_name"].split())[:60]
            call_id = kind.get("call_id")
            if call_id:
                if call_id in turn.finished_tool_ids:
                    return
                status = kind.get("status")
                finished = status in ("completed", "failed") if status else kind.get("ok") is not None
                if finished:
                    turn.active_tools.pop(call_id, None)
                    turn.finished_tool_ids.add(call_id)
                else:
                    turn.active_tools[call_id] = tool_name
            elif kind.get("ok") is None:
                turn.anonymous_tools.append(tool_name)
            elif turn.anonymous_tools:
                if tool_name in turn.anonymous_tools:
                    turn.anonymous_tools.remove(tool_name)
                else:
                    turn.anonymous_tools.pop()
        if event_type in ("thought_delta", "assistant_delta", "tool_call", "plan", "usage_updated"):
            if self._group_requests.get(session_id) == (turn.group_id, request_id):
                self.app.track_session_unread(turn.group_id, session_id, request_id, read_if_visible=False)
            self._record_activity(turn)
        if event_type == "assistant_delta":
            if turn.message_id is None:
                turn.summary_text += kind["text"]
            else:
                self.store.append_message_delta(turn.message_id, kind["text"])
                if self.next_stream_flush_at is None:
                    self.next_stream_flush_at = turn.last_activity_at + STREAM_FLUSH_INTERVAL
                self.app.message_changed(turn.group_id, turn.message_id)
        elif event_type == "tool_call":
            if turn.message_id is not None:
                self.store.flush_message_deltas(turn.message_id)
            if tool_name and turn.message_id is not None:
                self.store.update_message(turn.message_id, tool_hint=tool_name)
                self.app.message_changed(turn.group_id, turn.message_id)
        elif event_type == "completed":
            self._finish(turn, "completed")
        elif event_type == "failed":
            self._finish(turn, "failed", _error_hint(kind, "成员会话运行失败"))
        elif event_type == "cancelled":
            interrupted = self._steer_interrupting(session_id)
            self._finish(turn, "cancelled", "已插话打断" if interrupted else None)
