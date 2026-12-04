"""群聊点名、成员轮次及接力编排。"""

from __future__ import annotations

import re
from dataclasses import dataclass
from hashlib import sha256
from pathlib import Path
from typing import Any, Callable, Iterable

from prompts import build_identity_prompt, build_prompt, build_summary_prompt
import mcp
from store import OPEN_RUNS, execution_key, execution_member, execution_name
from ui import member_default_service_tier, member_default_thinking_level, member_thinking_levels


HUMAN_SENDERS = {"user", "brain"}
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


@dataclass
class Turn:
    member_id: str
    group_id: str
    session_id: str | None
    run_id: str | None = None
    message_id: int | None = None
    request_id: str | None = None
    started: bool = False
    queued: bool = False
    cancelled: bool = False
    identity_prompt: str = ""
    thinking_level: str | None = None
    next_cursor: int = 0
    delivered: tuple[int, ...] = ()
    image_sources: tuple[int, ...] = ()
    summary_until: int = 0
    summary_text: str = ""
    instance_slot: int | None = None
    resume_submission: Callable[[], None] | None = None

    @property
    def key(self) -> str:
        return execution_key(self.member_id, self.instance_slot)

    @property
    def sender(self) -> str:
        suffix = self.message_id if self.message_id is not None else f"summary:{self.key}"
        return f"plugin:agent-group:{suffix}"


class Orchestrator:
    def __init__(self, app: Any) -> None:
        self.app = app
        self.store = app.store
        self.turns: dict[str, Turn] = {}
        self.approvals: dict[str, dict] = {}
        self.questions: dict[str, dict] = {}
        self.usages: dict[str, dict] = {}
        self._seen_ahead: dict[str, set[int]] = {}
        self._controls_since_init: dict[str, set[str]] = {}
        self._pending_option_sync: dict[str, dict[str, str | None]] = {}

    def initialize(self) -> None:
        for session_id in self.store.session_tags().keys() - self.app.sessions.keys():
            member = self.store.member_for_session(session_id)
            topic_start = self.store.get_group(member["group_id"])["topic_start_msg_id"]
            self.store.update_execution(member, session_id=None, last_seen_msg_id=topic_start)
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
                            self._control_updated(kind, session_id, control)

            self.app.rpc(f"core.list_pending_{key}s", {}, loaded)

    def controls_for_group(self, group_id: str) -> list[dict]:
        controls = []
        for member in self.group_executions(group_id):
            session_id = member["session_id"]
            approval = self.approvals.get(session_id)
            question = self.questions.get(session_id)
            if approval:
                controls.append({"member": member, "approval": approval, "question": None})
            if question:
                controls.append({"member": member, "approval": None, "question": question})
        return controls

    def group_executions(self, group_id: str, members: list[dict] | None = None) -> list[dict]:
        members = self.store.list_members(group_id) if members is None else members
        instances = {}
        for instance in self.store.list_member_instances(group_id):
            instances.setdefault(instance["member_id"], []).append(instance)
        return [
            execution
            for member in members
            for execution in (
                [member] if member["max_concurrency"] == 1 else
                [execution_member(member, instance) for instance in instances.get(member["id"], ())]
            )
        ]

    def member_state(self, member: dict) -> dict:
        session_id = member["session_id"]
        session = self.app.sessions.get(session_id, {})
        usage = self.usages.get(session_id) or session.get("usage") or {}
        context = usage.get("context") or {}
        window = context.get("window_tokens")
        turn = self.turns.get(execution_key(member["id"], member.get("instance_slot")))
        if turn and turn.cancelled:
            status, status_hint = "running", "停止中"
        elif session_id in self.approvals:
            status, status_hint = "waiting", "待审批"
        elif session_id in self.questions:
            status, status_hint = "waiting", "待回答"
        elif turn or session.get("status") == "running":
            status, status_hint = "running", "排队中" if turn and turn.queued else "生成中"
        else:
            status, status_hint = "idle", None
        return {
            "status": status,
            "status_hint": status_hint,
            "context_percent": 100 * context["used_tokens"] / window if window else None,
            "model": usage.get("model") or session.get("model") or member["model"],
            "thinking_level": session.get("thinking_level"),
        }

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
            template_id, _, slot = key.partition("#")
            if template_id == member_id:
                execution = self.store.get_execution(member_id, int(slot) if slot else None)
                if not execution or not execution["session_id"]:
                    self._seen_ahead.pop(key)
        for controls in (self.approvals, self.questions):
            for session_id in list(controls):
                if self.store.member_for_session(session_id) is None:
                    controls.pop(session_id)
        self._pump(group_id)

    def start_new_topic(self, group_id: str) -> dict:
        group = self.store.get_group(group_id)
        if group is None or group["archived"]:
            raise ValueError("群聊不存在或已归档")
        members = self.store.list_members(group_id)
        if not members:
            raise ValueError("请先添加群成员")
        if not self.store.topic_has_content(group):
            raise ValueError("当前话题还没有内容")

        executions = self.group_executions(group_id, members)
        active_sessions = [
            member["session_id"] for member in executions
            if member["session_id"] and self.member_state(member)["status"] != "idle"
        ]
        stopped_runs = self.stop(group_id)
        for turn in list(self.turns.values()):
            if turn.group_id == group_id:
                self._finish(turn, "cancelled")
        for session_id in active_sessions:
            self.app.rpc("core.cancel_session", {"session_id": session_id})

        result = self.store.start_new_topic(group_id)
        for member in executions:
            self._seen_ahead.pop(execution_key(member["id"], member.get("instance_slot")), None)
            self.approvals.pop(member["session_id"], None)
            self.questions.pop(member["session_id"], None)
        self.app.sync_session_tags()
        mcp.register_resources(self.app)
        self.app.group_changed(group_id)
        return {**result, "stopped_runs": stopped_runs}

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
    ) -> dict:
        group = self.store.get_group(group_id)
        if group is None or group["archived"]:
            raise ValueError("群聊不存在或已归档")
        normalized_content = content.strip()
        if not normalized_content and not images:
            raise ValueError("请输入消息")
        if sender_type not in HUMAN_SENDERS and sender_type != "member":
            raise ValueError("无效的消息来源")
        members = self.store.list_members(group_id)
        by_id = {member["id"]: member for member in members}
        reference = self.store.get_message(reply_to_msg_id) if reply_to_msg_id is not None else None
        if reply_to_msg_id is not None and (reference is None or reference["group_id"] != group_id):
            raise ValueError("引用的消息不在当前群聊中")

        member = self.store.get_execution(sender_id, instance_slot) if sender_type == "member" and sender_id in by_id else None
        mentions, targets = self._targets(
            content, members, sender_type, member, trimmed_prefix=len(content) - len(content.lstrip()),
        )
        run = None
        image_sources = ()
        mode = "targeted"
        if sender_type in HUMAN_SENDERS:
            if "all" in mentions:
                targets = []
                for item in members:
                    slot = 1 if item["max_concurrency"] > 1 else None
                    level = mentions.get(execution_name(item, slot)) or mentions.get(item["display_name"]) or mentions["all"]
                    targets.append({"member_id": item["id"], "instance_slot": slot, "thinking_level": level})
                mode = "round_robin"
            elif not mentions and not any(
                re.search(rf"(?<![\w@-])@{re.escape(item['display_name'])}-\d+(?![\w-])",
                          _mask_code_spans(content), re.IGNORECASE)
                for item in members if item["max_concurrency"] > 1
            ):
                if reference is not None:
                    replied = by_id.get(reference["sender_id"]) if reference["sender_type"] == "member" else None
                    if replied:
                        slot = reference["instance_slot"]
                        if replied["max_concurrency"] == 1:
                            slot = None
                        elif slot is None:
                            slot = 1
                        if slot is None or slot <= replied["max_concurrency"]:
                            targets = [{"member_id": replied["id"], "instance_slot": slot}]
                else:
                    lead = by_id.get(group["lead_member_id"])
                    if lead:
                        targets = [{"member_id": lead["id"]}]
                        if lead["max_concurrency"] > 1:
                            targets[0]["excluded_slots"] = []
                    else:
                        self.app.toast("请 @成员 或在成员设置中指定一位 Lead")
        elif member is not None:
            sender_id = member["id"]
            sender_name = execution_name(member, instance_slot)
            turn = self.turns.get(execution_key(member["id"], instance_slot))
            if turn is not None and turn.run_id and not turn.cancelled:
                run = self.store.get_run(turn.run_id)
                image_sources = turn.image_sources

        if sender_name is None:
            sender_name = {"user": "你", "brain": "大脑", "member": "执行器"}[sender_type]
        message = self.store.append_message(
            group_id, sender_type, sender_name, normalized_content,
            sender_id=sender_id, relay_run_id=run["id"] if run else None, mentions=list(mentions),
            reply_to_msg_id=reply_to_msg_id, session_id=member["session_id"] if member else None,
            instance_slot=instance_slot, images=images,
        )
        pending = self._pending_entries(
            by_id, targets, message["id"], automatic=sender_type == "member", image_sources=image_sources,
        )
        if sender_type in HUMAN_SENDERS:
            run = self.store.create_run(group_id, message["id"], mode, pending)
            message = self.store.update_message(message["id"], relay_run_id=run["id"])
            if not pending:
                self.store.update_run(run["id"], status="completed")
        elif run is not None and run["status"] in OPEN_RUNS and pending:
            self._enqueue_automatic(run, pending)

        if sender_type != "user":
            self.app.received(group_id)
        self._pump(group_id)
        self.app.group_changed(group_id)
        return message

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

    def _slot_available(self, member: dict, slot: int | None) -> bool:
        if execution_key(member["id"], slot) in self.turns:
            return False
        execution = self.store.get_execution(member["id"], slot)
        # 单开仍由宿主处理原会话中正在执行的普通指令。
        return execution is None or (
            not self._has_control(execution["session_id"]) and (
                slot is None or self.app.sessions.get(execution["session_id"], {}).get("status") != "running"
            )
        )

    def _thinking_override(self, member: dict, level: str | None) -> str | None:
        if not level:
            return None
        runner = self.app.runners.get(member["runner_id"], {})
        session = self.app.sessions.get(member["session_id"], {})
        model = session.get("model", member["model"])
        return next(
            (option for option in member_thinking_levels(runner, model) if option.casefold() == level.casefold()),
            None,
        )

    def _pending_entries(
        self, members: dict, targets: list[dict], msg_id: int, *, automatic: bool,
        image_sources: tuple[int, ...] = (),
    ) -> list[dict]:
        entries = []
        for target in targets:
            member_id = target["member_id"]
            slot = target.get("instance_slot")
            member = self.store.get_execution(member_id, slot) if slot else members[member_id]
            entry = {**target, "msg_id": msg_id, "automatic": automatic,
                     "thinking_level": self._thinking_override(member or members[member_id], target.get("thinking_level"))}
            if slot is None:
                entry.pop("instance_slot", None)
            if image_sources:
                entry["image_sources"] = image_sources
            entries.append(entry)
        return entries

    def _enqueue_automatic(self, run: dict, entries: list[dict]) -> None:
        pending = run["pending_queue"]
        # 已排好顺序的成员会看到最新公共消息，收到显式档位时沿用原排位。
        round_robin_entries = {
            execution_key(entry["member_id"], entry.get("instance_slot")): entry
            for entry in pending if not entry["automatic"]
        } if run["mode"] == "round_robin" else {}
        changed = False
        for entry in entries:
            slot = entry.get("instance_slot")
            if "excluded_slots" in entry and 1 not in entry["excluded_slots"]:
                slot = 1
            key = execution_key(entry["member_id"], slot)
            scheduled = round_robin_entries.pop(key, None)
            if scheduled is None:
                pending.append(entry)
                changed = True
            else:
                if slot is not None and "target_name" in entry:
                    scheduled.update(msg_id=entry["msg_id"], target_name=entry["target_name"],
                                     target_start=entry["target_start"])
                    changed = True
                if entry["thinking_level"] and entry["thinking_level"] != scheduled.get("thinking_level"):
                    scheduled["thinking_level"] = entry["thinking_level"]
                    changed = True
                if "image_sources" in entry:
                    sources = scheduled.get("image_sources", [])
                    merged = list(dict.fromkeys([*sources, *entry["image_sources"]]))
                    if merged != sources:
                        scheduled["image_sources"] = merged
                        changed = True
        if changed:
            self.store.update_run(run["id"], pending_queue=pending)

    def _has_control(self, session_id: str | None) -> bool:
        return session_id in self.approvals or session_id in self.questions

    def _pump(self, group_id: str) -> None:
        group = self.store.get_group(group_id)
        if group is None or group["archived"]:
            return
        for initial in self.store.list_runs(group_id, OPEN_RUNS):
            # 派单回调可能已经推进接力状态。
            run = self.store.get_run(initial["id"])
            while run["status"] in OPEN_RUNS:
                jobs = [
                    turn for turn in self.turns.values()
                    if turn.run_id == run["id"] and not turn.cancelled
                ]
                waiting = any(self._has_control(turn.session_id) for turn in jobs)
                if waiting and (run["mode"] == "round_robin" or not run["pending_queue"]):
                    if run["status"] != "paused_by_control":
                        self.store.update_run(run["id"], status="paused_by_control")
                    break

                pending = run["pending_queue"]
                if not pending:
                    status = "active" if jobs else "completed"
                    if run["status"] != status:
                        self.store.update_run(run["id"], status=status)
                    break
                if run["mode"] == "round_robin" and jobs:
                    if run["status"] != "active":
                        self.store.update_run(run["id"], status="active")
                    break

                members = {member["id"]: member for member in self.store.list_members(group_id)}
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
                candidates = pending[:1] if run["mode"] == "round_robin" else pending
                entry = None
                for candidate in candidates:
                    member = members[candidate["member_id"]]
                    if member["max_concurrency"] == 1:
                        slots = [None]
                    elif "excluded_slots" in candidate:
                        slots = [slot for slot in range(1, member["max_concurrency"] + 1)
                                 if slot not in candidate["excluded_slots"]]
                    else:
                        slots = [candidate.get("instance_slot") or 1]
                    for slot in slots:
                        if self._slot_available(member, slot):
                            entry = candidate
                            break
                        execution = self.store.get_execution(member["id"], slot)
                        waiting |= execution is not None and self._has_control(execution["session_id"])
                    if entry is not None:
                        break
                if entry is None:
                    status = "paused_by_control" if waiting else "active"
                    if run["status"] != status:
                        self.store.update_run(run["id"], status=status)
                    break

                if slot is not None:
                    member = self.store.get_execution(member["id"], slot) or execution_member(
                        member, self.store.get_or_create_instance(member["id"], slot),
                    )
                self.store.update_run(
                    run["id"], status="active", pending_queue=[item for item in pending if item is not entry],
                )
                self._start_turn(group, member, run["id"], entry)
                run = self.store.get_run(run["id"])

    def _start_turn(
        self, group: dict, member: dict, run_id: str, entry: dict,
    ) -> None:
        trigger_id = entry["msg_id"]
        slot = member.get("instance_slot")
        name = execution_name(member, slot)
        message = self.store.append_message(
            group["id"], "member", name,
            sender_id=member["id"], relay_run_id=run_id, reply_to_msg_id=trigger_id,
            session_id=member["session_id"], instance_slot=slot, status="streaming",
        )
        turn = Turn(
            member["id"], group["id"], member["session_id"], run_id, message["id"],
            thinking_level=self._thinking_override(member, entry.get("thinking_level")), instance_slot=slot,
        )
        self.turns[turn.key] = turn
        trigger = self.store.get_message(trigger_id)
        members = self.store.list_members(group["id"])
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
            self._send_context(turn, group, member, trigger, directed, entry.get("image_sources", ()))
            return

        created_thinking_level = self._desired_thinking_level(member, turn.thinking_level)
        service_tier = member["service_tier"]
        permission_mode = member["permission_mode"]

        def created(ok: bool, result: Any, error: Any) -> None:
            if self.turns.get(turn.key) is not turn:
                return
            current = self.store.get_execution(turn.member_id, slot)
            if ok and not turn.cancelled and current is not None and current["session_id"] is None:
                turn.session_id = result["id"]
                resolved = {**result}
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
                self._finish(turn, "failed", "创建成员会话失败")
            else:
                self._send_context(
                    turn, self.store.get_group(turn.group_id), current, trigger, directed, entry.get("image_sources", ()),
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
            "workspace_id": group["workspace_id"],
            "runner_id": member["runner_id"],
            "title": title or name,
            "model": member["model"],
            "thinking_level": created_thinking_level,
            "service_tier": service_tier,
            "permission_mode": permission_mode,
        }, created)

    def _identity_prompt(self, group: dict, member: dict) -> str:
        return build_identity_prompt(
            group, member, self.store.list_members(group["id"]), self.app.runners, self.app.sessions,
            instance_slot=member.get("instance_slot"),
        )

    def _send_context(
        self, turn: Turn, group: dict, member: dict, trigger: dict, directed: str | None,
        inherited_sources: Iterable[int],
    ) -> None:
        cursor = max(member["last_seen_msg_id"], group["topic_start_msg_id"])
        seen_ahead = self._seen_ahead.get(turn.key, set())
        trigger_id = trigger["id"]
        run = self.store.get_run(turn.run_id) if turn.run_id else None
        is_round_robin = (
            run is not None and run["mode"] == "round_robin"
            and (turn.instance_slot is None or directed is None)
        )

        messages: list[dict[str, Any]] = []
        if is_round_robin:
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
                group["id"], member["id"], newest, turn.instance_slot,
            ))
            turn.delivered = tuple(message["id"] for message in messages if message["id"] > turn.next_cursor)
        else:
            if trigger is not None:
                if trigger["sender_type"] in HUMAN_SENDERS and trigger.get("reply_to_msg_id") is not None:
                    ref = self.store.get_message(trigger["reply_to_msg_id"])
                    if ref is not None and ref["id"] != trigger["id"]:
                        messages.append({**ref, "quoted": True})
                messages.append({**trigger, "content": directed} if directed is not None else trigger)
            turn.next_cursor = max(cursor, trigger_id)
            turn.delivered = ()

        # 保留定向正文的原有范围，只从引用和上一棒实际收到的消息补图。
        included_ids = {message["id"] for message in messages}
        references = (
            message["reply_to_msg_id"] for message in messages
            if message["reply_to_msg_id"] is not None and not message.get("quoted")
        )
        for message_id in dict.fromkeys([*references, *inherited_sources]):
            if message_id not in included_ids:
                source = self.store.get_message(message_id)
                if source is not None and source["images"]:
                    messages.append({**source, "content": "", "quoted": True})
        turn.image_sources = tuple(message["id"] for message in messages if message["images"])

        identity = self._identity_prompt(group, member)
        if not member["prompt_seeded"] or member["identity_prompt_hash"] != sha256(identity.encode()).hexdigest():
            turn.identity_prompt = identity
        prompt = build_prompt(messages, turn.identity_prompt)
        self._submit(turn, prompt, member, messages)

    def _desired_thinking_level(self, member: dict, override: str | None) -> str | None:
        return override if override is not None else member["thinking_level"]

    def _sync_target_thinking_level(
        self, member: dict, override: str | None, current_level: str | None,
    ) -> tuple[bool, str | None]:
        if override is not None:
            return (current_level != override, override)
        if member["thinking_level"] is not None:
            return (current_level != member["thinking_level"], member["thinking_level"])
        runner = self.app.runners.get(member["runner_id"], {})
        session = self.app.sessions.get(member.get("session_id"), {})
        model = session.get("model", member.get("model"))
        default_level = member_default_thinking_level(runner, model)
        if current_level is not None and current_level != default_level:
            return (True, default_level)
        return (False, None)

    def _flush_pending_option_sync(self, session_id: str | None) -> None:
        if not session_id or session_id not in self._pending_option_sync:
            return
        if any(turn.session_id == session_id and not turn.cancelled for turn in self.turns.values()):
            return
        session = self.app.sessions.get(session_id, {})
        if session.get("status") == "running":
            return
        changes = {key: value for key, value in self._pending_option_sync.pop(session_id).items()
                   if session.get(key) != value}
        if not changes:
            return

        def synced(ok: bool, result: Any, _error: Any) -> None:
            if ok:
                current = self.app.sessions.get(session_id)
                if current is not None:
                    current.update({key: (result or {}).get(key, value) for key, value in changes.items()})

        self.app.rpc("core.update_session", {"session_id": session_id, **changes}, synced)

    def _submit(self, turn: Turn, prompt: str, member: dict, messages: list[dict]) -> None:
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
        if turn.message_id is not None:
            sync_thinking, desired_level = self._sync_target_thinking_level(
                member, turn.thinking_level, session.get("thinking_level"),
            )
            if sync_thinking:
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

        def wait_for_permission_sync():
            # 宿主队列不能覆盖权限，等会话空闲后在送出指令前同步。
            self._pending_option_sync[turn.session_id] = changes
            turn.resume_submission = lambda: self._submit(turn, prompt, member, messages)

        if "permission_mode" in changes and session.get("status") == "running":
            wait_for_permission_sync()
            return

        def dispatch(synced: dict) -> None:
            if self.turns.get(turn.key) is not turn:
                return
            if turn.cancelled:
                self._finish(turn, "cancelled")
                return
            params = dict(base_params)
            if turn.thinking_level is not None:
                params["thinking_level"] = turn.thinking_level
            pending = {key: value for key, value in changes.items() if value != synced.get(key)}
            params.update({key: value for key, value in pending.items()
                           if value is not None and key != "permission_mode"})
            if "service_tier" in pending and pending["service_tier"] is None and default_service_tier is not None:
                params["service_tier"] = default_service_tier

            def queued(ok: bool, result: Any, error: Any) -> None:
                if ok and result.get("outcome") == "queued":
                    self._accepted(turn, result["queued_id"], queued=True)
                elif ok and result.get("request_id"):
                    self._accepted(turn, result["request_id"])
                elif not turn.started:
                    self._finish(turn, "failed", "加入会话队列失败")

            def sent(ok: bool, result: Any, error: Any) -> None:
                if ok and result.get("request_id"):
                    self._accepted(turn, result["request_id"])
                elif not turn.cancelled and not turn.started and (error or {}).get("code") == "busy":
                    if pending:
                        self._pending_option_sync[turn.session_id] = pending
                    self.app.rpc("core.submit_follow_up", {**params, "mode": "queue"}, queued)
                elif not turn.started:
                    self._finish(turn, "failed", "发送成员指令失败")

            if self.app.sessions.get(turn.session_id, {}).get("status") == "running":
                if pending:
                    self._pending_option_sync[turn.session_id] = pending
                self.app.rpc("core.submit_follow_up", {**params, "mode": "queue"}, queued)
            else:
                self.app.rpc("core.send_prompt", params, sent)

        if changes and session.get("status") != "running":
            def updated(ok: bool, result: Any, error: Any) -> None:
                if self.turns.get(turn.key) is not turn:
                    return
                if turn.cancelled:
                    self._finish(turn, "cancelled")
                    return
                if ok:
                    synced = self.app.sessions.setdefault(turn.session_id, {"id": turn.session_id})
                    synced.update({key: (result or {}).get(key, value) for key, value in changes.items()})
                    self._pending_option_sync.pop(turn.session_id, None)
                elif "permission_mode" in changes:
                    if (error or {}).get("code") == "busy":
                        wait_for_permission_sync()
                    else:
                        self._pending_option_sync.pop(turn.session_id, None)
                        self._finish(turn, "failed", "同步成员执行权限失败")
                    return
                else:
                    self._pending_option_sync[turn.session_id] = changes
                    synced = self.app.sessions.get(turn.session_id, {})
                dispatch(synced)

            self.app.rpc("core.update_session", {"session_id": turn.session_id, **changes}, updated)
        else:
            dispatch(session)

    def _accepted(self, turn: Turn, request_id: str, queued: bool = False) -> None:
        if self.turns.get(turn.key) is not turn:
            if turn.cancelled and turn.request_id is None:
                turn.request_id = request_id
                turn.queued = queued
                self._cancel_request(turn)
            return
        turn.request_id = request_id
        if turn.cancelled:
            turn.queued = queued and not turn.started
            self._cancel_request(turn)
            self._finish(turn, "cancelled")
        elif not turn.started and queued:
            turn.queued = True
            if turn.message_id is not None:
                self.store.update_message(turn.message_id, request_id=request_id, tool_hint="排队中")
                self.app.message_changed(turn.group_id, turn.message_id)
        elif not turn.started:
            self._started(turn, request_id)

    def _started(self, turn: Turn, request_id: str) -> None:
        if turn.started:
            return
        turn.request_id = request_id
        turn.started = True
        turn.queued = False
        if turn.message_id is not None:
            member = self.store.get_execution(turn.member_id, turn.instance_slot)
            thinking_level = turn.thinking_level
            if member is not None and member["session_id"] == turn.session_id:
                session = self.app.sessions.get(turn.session_id, {})
                runner = self.app.runners.get(member["runner_id"], {})
                model = session.get("model", member["model"])
                thinking_level = (
                    thinking_level or session.get("thinking_level", member["thinking_level"])
                    or member_default_thinking_level(runner, model)
                )
                changes = {"last_seen_msg_id": turn.next_cursor}
                if turn.identity_prompt and turn.identity_prompt == self._identity_prompt(
                    self.store.get_group(turn.group_id), member,
                ):
                    changes["prompt_seeded"] = True
                    changes["identity_prompt_hash"] = sha256(turn.identity_prompt.encode()).hexdigest()
                self.store.update_execution(member, **changes)
                ahead = self._seen_ahead.get(turn.key, set()).union(turn.delivered)
                ahead = {msg_id for msg_id in ahead if msg_id > turn.next_cursor}
                if ahead:
                    self._seen_ahead[turn.key] = ahead
                else:
                    self._seen_ahead.pop(turn.key, None)
            self.store.update_message(
                turn.message_id, request_id=request_id, tool_hint=None, thinking_level=thinking_level,
            )
            self.app.message_changed(turn.group_id, turn.message_id)

    def _finish(self, turn: Turn, status: str, hint: str | None = None) -> None:
        if self.turns.get(turn.key) is not turn:
            return
        if turn.cancelled:
            status, hint = "cancelled", None
        self.turns.pop(turn.key)
        member = self.store.get_execution(turn.member_id, turn.instance_slot)
        if turn.message_id is None:
            if status == "completed" and turn.summary_text.strip() and member and member["session_id"] == turn.session_id:
                self.store.reset_member_session(
                    turn.member_id, turn.summary_text.strip(), turn.summary_until, turn.instance_slot,
                )
                self._seen_ahead.pop(turn.key, None)
                self.app.sync_session_tags()
                self.app.toast("会话已重置", "success")
            elif status != "cancelled":
                self.app.toast("未能重置会话", "warning")
        else:
            message = self.store.get_message(turn.message_id)
            mentions = {}
            if status == "completed":
                members = self.store.list_members(turn.group_id)
                mentions, targets = self._targets(message["content"], members, "member", member)
                run = self.store.get_run(turn.run_id)
                if targets and run is not None and run["status"] in OPEN_RUNS:
                    self._enqueue_automatic(run, self._pending_entries(
                        {item["id"]: item for item in members}, targets, message["id"], automatic=True,
                        image_sources=turn.image_sources,
                    ))
            thinking_level = message["thinking_level"]
            if turn.started and thinking_level is None:
                thinking_level = self.app.sessions.get(turn.session_id, {}).get("thinking_level")
            self.store.update_message(
                turn.message_id, status=status, mentions=list(mentions), tool_hint=hint, thinking_level=thinking_level,
            )
            if status in ("completed", "failed"):
                self.app.received(turn.group_id)

        self._flush_pending_option_sync(turn.session_id)
        self._pump(turn.group_id)
        self.app.group_changed(turn.group_id)

    def _cancel_request(self, turn: Turn) -> None:
        if turn.queued:
            def removed(ok: bool, result: Any, error: Any) -> None:
                if not ok or not result["removed"]:
                    self.app.rpc("core.cancel_request", {"request_id": turn.request_id})

            self.app.rpc("core.remove_queued", {
                "session_id": turn.session_id, "queued_id": turn.request_id,
            }, removed)
        else:
            self.app.rpc("core.cancel_request", {"request_id": turn.request_id})

    def _cancel_turn(self, turn: Turn) -> None:
        if turn.cancelled:
            return
        turn.cancelled = True
        if turn.resume_submission is not None:
            self._pending_option_sync.pop(turn.session_id, None)
            self._finish(turn, "cancelled")
        elif turn.request_id is not None:
            self._cancel_request(turn)
            self._finish(turn, "cancelled")
        elif turn.message_id is not None:
            self.store.update_message(turn.message_id, status="cancelled", tool_hint=None)

    def stop_member(self, group_id: str, member_id: str, instance_slot: int | None = None) -> None:
        member = self.store.get_member(member_id)
        if member is None or member["group_id"] != group_id:
            return

        for run in self.store.list_runs(group_id, OPEN_RUNS):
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

        for execution in self.group_executions(group_id, [member]):
            slot = execution.get("instance_slot")
            if instance_slot is not None and slot != instance_slot:
                continue
            turn = self.turns.get(execution_key(member_id, slot))
            if turn is not None:
                self._cancel_turn(turn)
            elif execution["session_id"] and self.member_state(execution)["status"] != "idle":
                self.app.rpc("core.cancel_session", {"session_id": execution["session_id"]})

        self._pump(group_id)
        self.app.group_changed(group_id)

    def stop(self, group_id: str, run_id: str | None = None) -> int:
        runs = [run for run in self.store.list_runs(group_id, OPEN_RUNS) if run_id is None or run["id"] == run_id]
        stopped = {run["id"] for run in runs}
        for run in runs:
            self.store.update_run(run["id"], status="stopped", pending_queue=[])
        for turn in list(self.turns.values()):
            if turn.group_id != group_id or (run_id is not None and turn.run_id not in stopped):
                continue
            self._cancel_turn(turn)
        self.app.group_changed(group_id)
        return len(stopped)

    def reset_member(self, member_id: str, instance_slot: int | None = None) -> None:
        member = self.store.get_execution(member_id, instance_slot)
        if member is None or not member["session_id"]:
            self.app.toast("成员还没有会话")
            return
        if self.member_state(member)["status"] != "idle":
            self.app.toast("请等待成员会话当前轮次结束", "warning")
            return
        group = self.store.get_group(member["group_id"])
        if group["archived"]:
            return
        cursor = max(group["summary_until_msg_id"], group["topic_start_msg_id"])
        messages = self.store.context_messages(group["id"], "", cursor)
        newest = max((message["id"] for message in messages), default=cursor)
        safe = max(cursor, self.store.context_watermark(group["id"], "", newest))
        turn = Turn(member_id, group["id"], member["session_id"], summary_until=safe, instance_slot=instance_slot)
        self.turns[turn.key] = turn
        messages = [message for message in messages if message["id"] <= safe]
        self._submit(turn, build_summary_prompt(group, messages), member, messages)
        self.app.group_changed(group["id"])

    def respond_approval(self, session_id: str, approval_id: str, option_id: str | None) -> None:
        self._respond("approval", session_id, approval_id, {"option_id": option_id})

    def answer_question(self, session_id: str, question_id: str, answers: list[dict] | None) -> None:
        self._respond("question", session_id, question_id, {"answers": answers})

    def _respond(self, kind: str, session_id: str, control_id: str, data: dict) -> None:
        controls = self.approvals if kind == "approval" else self.questions
        control = controls.get(session_id)
        id_field = f"{kind}_id"
        if control is None or control[id_field] != control_id:
            return

        def responded(ok: bool, result: Any, error: Any) -> None:
            if not ok:
                self.app.toast("提交失败，请检查原会话中的待处理请求", "warning")

        method = "core.respond_approval" if kind == "approval" else "core.answer_question"
        self.app.rpc(method, {"session_id": session_id, id_field: control_id, **data}, responded)

    def _control_updated(self, kind: str, session_id: str, control: dict | None) -> None:
        member = self.store.member_for_session(session_id)
        if member is None:
            return
        if kind in self._controls_since_init:
            self._controls_since_init[kind].add(session_id)
        controls = self.approvals if kind == "approval" else self.questions
        if control:
            controls[session_id] = control
        else:
            controls.pop(session_id, None)
        self._pump(member["group_id"])
        self.app.group_changed(member["group_id"])

    def handle_event(self, event: str, params: dict) -> None:
        if event == "core.session_event":
            self._session_event(params["event"])
        elif event in ("core.approval_updated", "core.question_updated"):
            kind = "approval" if event == "core.approval_updated" else "question"
            self._control_updated(kind, params["session_id"], params[kind])
        elif event == "core.usage_updated":
            session_id = params["session_id"]
            self.usages[session_id] = params["usage"]
            member = self.store.member_for_session(session_id)
            if member:
                self.app.group_changed(member["group_id"])
        elif event == "core.session_updated":
            session_id = params["session"]["id"]
            member = self.store.member_for_session(session_id)
            idle = params["session"]["status"] != "running"
            if idle:
                self._flush_pending_option_sync(session_id)
            if member:
                if idle:
                    turn = self.turns.get(execution_key(member["id"], member.get("instance_slot")))
                    if turn and turn.resume_submission is not None:
                        resume = turn.resume_submission
                        turn.resume_submission = None
                        self._pending_option_sync.pop(session_id, None)
                        resume()
                    elif member.get("instance_slot") is not None:
                        self._pump(member["group_id"])
                self.app.group_changed(member["group_id"])
        elif event == "core.session_deleted":
            session_id = params["session_id"]
            self.usages.pop(session_id, None)
            self.approvals.pop(session_id, None)
            self.questions.pop(session_id, None)
            self._pending_option_sync.pop(session_id, None)
            member = self.store.member_for_session(session_id)
            if member:
                topic_start = self.store.get_group(member["group_id"])["topic_start_msg_id"]
                self.store.update_execution(member, session_id=None, last_seen_msg_id=topic_start)
                key = execution_key(member["id"], member.get("instance_slot"))
                self._seen_ahead.pop(key, None)
                self.app.sync_session_tags()
                turn = self.turns.get(key)
                if turn and turn.session_id == session_id:
                    self._finish(turn, "failed", "成员会话已删除")
                else:
                    self._pump(member["group_id"])
                    self.app.group_changed(member["group_id"])
        elif event == "core.request_persistence_failed":
            member = self.store.member_for_session(params["session_id"])
            turn = self.turns.get(execution_key(member["id"], member.get("instance_slot"))) if member else None
            if turn and turn.request_id == params["request_id"]:
                self._finish(turn, "failed", "会话结果保存失败")
        elif event == "core.queue_start_failed":
            member = self.store.member_for_session(params["session_id"])
            turn = self.turns.get(execution_key(member["id"], member.get("instance_slot"))) if member else None
            if turn and turn.queued:
                self._cancel_request(turn)
                self._finish(turn, "failed", "会话队列启动失败")

    def _session_event(self, event: dict) -> None:
        session_id = event["session_id"]
        turn = next((turn for turn in self.turns.values() if turn.session_id == session_id), None)
        if turn is None:
            return
        kind = event["kind"]
        event_type = kind["type"]
        request_id = event["request_id"]
        if request_id is None:
            return
        if event_type == "prompt" and kind["sender"] == turn.sender:
            if turn.cancelled:
                turn.request_id = request_id
                turn.queued = False
                self._cancel_request(turn)
                self._finish(turn, "cancelled")
            else:
                self._started(turn, request_id)
            return
        if turn.cancelled or turn.request_id != request_id:
            if turn.queued and event_type in ("failed", "cancelled"):
                self._cancel_request(turn)
                self._finish(turn, "failed", "上一轮未完成，已取消排队")
            return

        if event_type == "assistant_delta":
            if turn.message_id is None:
                turn.summary_text += kind["text"]
            else:
                message = self.store.get_message(turn.message_id)
                self.store.update_message(turn.message_id, content=message["content"] + kind["text"])
                self.app.message_changed(turn.group_id, turn.message_id)
        elif event_type == "tool_call" and turn.message_id is not None:
            tool_name = " ".join(kind["tool_name"].split())[:60]
            if tool_name:
                self.store.update_message(turn.message_id, tool_hint=tool_name)
                self.app.message_changed(turn.group_id, turn.message_id)
        elif event_type == "completed":
            self._finish(turn, "completed")
        elif event_type == "failed":
            self._finish(turn, "failed", "成员会话运行失败")
        elif event_type == "cancelled":
            self._finish(turn, "cancelled")
