"""群聊的 GPUI 声明式界面，由 Tether 宿主渲染。"""

import math
import time
from collections import Counter
from datetime import datetime

from store import execution_key, execution_name, same_member_selection
from zlib import crc32


MISSING = "未提供"
GENERIC_LIMIT_LABELS = {"主要额度", "次要额度", "额度窗口"}
COMPOSER_KEY = "composer_input"
IDENTITY_TONES = ("info", "accent", "success", "brain")
PERMISSION_PRESENTATION = {
    "read_only": ("只读", "muted"),
    None: ("跟随全局", "muted"),
    "auto_execute": ("工作区自动", "info"),
    "full_access": ("完全访问", "warning"),
    "cli_default": ("跟随 CLI", "muted"),
}


def _text(value, style=None, tone=None, **props):
    node = {"kind": "text", "value": value, **props}
    if style:
        node["style"] = style
    if tone:
        node["tone"] = tone
    return node


def _button(label, action_id=None, *, payload=None, icon=None, icon_only=True, **props):
    node = {"kind": "button", "label": label, **props}
    if action_id is not None:
        node["action_id"] = action_id
    if icon is not None:
        node.update(icon=icon, icon_only=icon_only)
        node.setdefault("tooltip", label)
    if payload is not None:
        node["payload"] = payload
    return node


def _row(children, **props):
    return {"kind": "row", "gap": "sm", "align": "center", "children": children, **props}


def _preview(content, limit=100):
    line = " ".join(content.split())
    return line if len(line) <= limit else f"{line[:limit - 1]}…"


def _display_content(message):
    content = message["content"]
    if message["sender_type"] == "system" and content.startswith("新话题："):
        return "开启新话题"
    return content


def _message_preview(message, limit=100):
    content = _display_content(message)
    return _preview(f"[图片] {content}" if message.get("images") else content, limit=limit)


def _member_tone(member, sender_type="member"):
    if sender_type == "brain":
        return "brain"
    if member.get("is_lead"):
        return "accent"
    if member.get("runner_id") == "codex" or member.get("can_edit_files"):
        return "success"
    return IDENTITY_TONES[member.get("sort_order", 0) % len(IDENTITY_TONES)]


def build_left_sidebar(groups, workspaces, selected_group_id, active_group_ids, template_count):
    grouped = {}
    for group in groups:
        grouped.setdefault(group["workspace_id"], []).append(group)

    sections = []
    now = datetime.now()
    for workspace_id, workspace_groups in grouped.items():
        workspace = workspaces.get(workspace_id)
        rows = [_text(workspace["name"] if workspace else "工作区已移除", "caption", "muted", truncate=True)]
        for group in workspace_groups:
            group_id = group["id"]
            selected = group_id == selected_group_id
            timestamp = group["last_message_at_ms"]
            updated = datetime.fromtimestamp(
                (timestamp if timestamp is not None else group["created_at_ms"]) / 1000,
            )
            minutes = int((now - updated).total_seconds() // 60)
            days = (now.date() - updated.date()).days
            if minutes < 1:
                relative_time = "刚刚"
            elif minutes < 60:
                relative_time = f"{minutes}分"
            elif days == 0:
                relative_time = f"{minutes // 60}小时"
            elif days == 1:
                relative_time = "昨天"
            else:
                relative_time = updated.strftime("%m-%d")

            preview = "暂无消息"
            if timestamp is not None:
                content = _preview(group["last_message_preview"]) or "…"
                sender = group["last_message_sender"]
                preview = f"{sender}：{content}" if sender else content
            status = []
            if group_id in active_group_ids:
                status.append({"kind": "dot", "tone": "info", "size": 6, "pulse": True})
            if group["unread_count"]:
                status.append({"kind": "badge", "label": str(group["unread_count"]), "tone": "danger"})

            rows.append({
                "kind": "box", "key": f"group-{group_id}", "padding": "sm", "gap": "sm",
                "direction": "row", "align": "center", "radius": "md", "border": False,
                **({"surface": "accent", "tone": "accent"} if selected else {}),
                "action_id": "select_group", "payload": {"group_id": group_id},
                "children": [
                    {"kind": "avatar", "name": group["name"], "size": "sm",
                     "tone": IDENTITY_TONES[crc32(group_id.encode()) % len(IDENTITY_TONES)]},
                    {"kind": "column", "grow": True, "gap": "xs", "children": [
                        _row([
                            {"kind": "box", "grow": True, "children": [_text(group["name"], "label", truncate=True)]},
                            _text(relative_time, "caption", "muted", truncate=True),
                        ], justify="between", gap="xs", wrap=False),
                        _row([
                            {"kind": "box", "grow": True, "children": [_text(preview, "caption", "muted", truncate=True)]},
                            *status,
                        ], justify="between", gap="xs", wrap=False),
                    ]},
                ],
            })
        if sections:
            sections.append({"kind": "divider"})
        sections.append({
            "kind": "column", "key": f"workspace-{workspace_id}", "gap": "xs", "children": rows,
        })
    return {
        "kind": "column",
        "key": "sidebar-root",
        "gap": "sm",
        "children": [
            _row([
                _text("群聊", "label"),
                _button("新建群聊", "new_group", icon="plus", tone="ghost", size="xs"),
            ], key="sidebar-header", justify="between", wrap=False),
            _button(f"成员模版 ({template_count})", "open_member_templates", icon="layers",
                    icon_only=False, tone="ghost", size="xs", full_width=True),
            *sections,
        ],
    }


def build_message_card(message, member=None, reply_to=None, member_state=None, *, expanded=False):
    message_id = message["id"]
    sender_type = message["sender_type"]
    card = {"kind": "chat_message", "key": f"msg-{message_id}"}
    if sender_type == "system":
        card.update(role="system", content=_display_content(message))
        if message["sender_name"] == "群聊看门狗":
            card.update(appearance="warning", sender={"name": "群聊看门狗", "icon": "circle-alert"})
        return card

    group_payload = {"group_id": message["group_id"]}
    content = message["content"]
    sender = message["sender_name"] or ("大脑" if sender_type == "brain" else "成员")
    card["content_format"] = "plain" if sender_type == "user" else "markdown"
    card["images"] = [
        {"path": image["path"], "media_type": image["media_type"], "alt": image.get("filename") or "图片"}
        for image in message.get("images", ())
    ]
    timestamp = datetime.fromtimestamp(message["created_at_ms"] / 1000).strftime("%H:%M")
    reply_button = _button(
        "引用", "reply", payload={**group_payload, "msg_id": message_id}, icon="reply", tone="ghost", size="xs",
    )
    quoted_id = message["reply_to_msg_id"]
    directions = []
    if mentions := message["mentions"]:
        targets = "全体成员" if "all" in mentions else _preview(
            "、".join(mentions[:3]) + ("…" if len(mentions) > 3 else ""), 66,
        )
        directions.append(f"{sender} → {targets}")
    if quoted_id:
        origin = reply_to["sender_name"] if reply_to else f"消息 #{quoted_id}"
        directions.append(f"{sender} ↩ {origin}")
        quote = _message_preview(reply_to) if reply_to else f"消息 #{quoted_id}"
        if reply_to and reply_to["sender_type"] != "user":
            quote = f"{origin} · {quote}"
        card["reply_to"] = {"label": quote}
    if directions:
        card["directions"] = directions

    if sender_type == "user":
        card.update(role="user", content=content, actions=[reply_button], timestamp=timestamp)
        if content.strip():
            card["copy_text"] = content
        return card

    member = member or {}
    member_state = member_state or {}
    session_id = message.get("session_id")
    model = message.get("model")
    if not model and session_id == member.get("session_id"):
        model = member_state.get("model") or member.get("model")
    badges = []
    if sender_type == "brain":
        badges.append({"label": "大脑", "tone": "brain"})
    elif member.get("is_lead"):
        badges.append({"label": "Lead", "tone": "accent"})
    status = message["status"]
    tool_hint = message["tool_hint"]
    waiting = status == "streaming" and member_state.get("status") == "waiting"
    queued = status == "streaming" and tool_hint == "排队中" and not waiting
    foldable = sender_type == "member" and not member.get("is_lead") and status == "completed" and (
        len(content) > 400 or len(content.splitlines()) > 10
    )
    metadata = [
        message.get("thinking_level") if sender_type == "member" else None,
        "排队中" if queued else None,
        "已完成" if foldable else None,
    ]
    card.update(role="assistant", sender={
        "name": sender, "avatar_tone": _member_tone(member, sender_type), "model": model, "badges": badges,
        "subtitle": " · ".join(filter(None, metadata)) or None,
    })
    if session_id and (request_id := message.get("request_id")):
        card["source_turn"] = {"session_id": session_id, "request_id": request_id}

    if foldable:
        card.update(appearance="compact", collapsed=not expanded)
    if foldable and not expanded:
        lines = [line.strip() for line in content.splitlines() if line.strip()]
        preview = "\n".join(_preview(line, 100) for line in lines[:3])
        if len(lines) > 3 and not preview.endswith("…"):
            preview += "…"
        card["collapsed_preview"] = preview
    elif content:
        card["content"] = content
    if status == "streaming":
        if not queued:
            badges.append({
                "label": (member_state.get("status_hint") or "待审批") if waiting else "生成中",
                "tone": "warning" if waiting else "info", "dot": True,
            })
        if tool_hint and not queued and "source_turn" not in card:
            card["status_detail"] = f"› {_preview(tool_hint)}"
        return card
    if status == "failed":
        card.update(appearance="danger", status_detail=tool_hint or "回复失败", status_tone="danger")
    elif status == "cancelled":
        card["status_detail"] = "已停止"

    actions = []
    if foldable:
        actions.append(_button(
            "收起" if expanded else "展开全文", "toggle_message",
            payload={**group_payload, "msg_id": message_id},
            icon=None if expanded else "chevron-down", icon_only=False, tone="ghost", size="xs",
        ))
    actions.append(reply_button)
    if session_id:
        actions.append(_button(
            "查看原会话", "open_session", payload={"session_id": session_id},
            icon="external-link", tone="ghost", size="xs",
        ))
    card.update(actions=actions, timestamp=timestamp)
    return card


def _composer_control(control):
    member = control["member"]
    actor = execution_name(member, member.get("instance_slot"))
    approval = control["approval"]
    if approval:
        session_id = approval["session_id"]
        approval_id = approval["approval_id"]
        payload = {"session_id": session_id, "approval_id": approval_id}
        options = [
            {**option, "action_id": "respond_approval", "payload": {**payload, "option_id": option["id"]}}
            for option in approval["options"]
        ]
        if all(option["allow"] for option in options):
            options.append({
                "id": "deny", "label": "拒绝", "allow": False,
                "action_id": "respond_approval", "payload": {**payload, "option_id": None},
            })
        card = {
            "kind": "approval", "id": f"approval-{session_id}-{approval_id}", "title": approval["title"],
            "detail": approval.get("detail"), "options": options,
        }
    else:
        question = control["question"]
        session_id = question["session_id"]
        question_id = question["question_id"]
        payload = {"session_id": session_id, "question_id": question_id}
        card = {
            "kind": "question", "id": f"question-{session_id}-{question_id}",
            "title": "待回答" if question["questions"] else "待处理提问",
            "message": question.get("message"), "questions": question["questions"],
            "submit_action_id": "answer_question", "submit_payload": payload,
            "skip_action_id": "answer_question", "skip_payload": payload,
        }
    return {
        **card, "actor": actor,
        "extra_actions": [_button(
            "查看原会话", "open_session", payload={"session_id": session_id},
            icon="external-link", tone="ghost", size="xs",
        )],
    }


def _format_date_label(timestamp_ms, today):
    if timestamp_ms is None:
        return ""
    message_date = datetime.fromtimestamp(timestamp_ms / 1000).date()
    days_ago = (today - message_date).days
    return {0: "今天", 1: "昨天"}.get(days_ago, f"{message_date.month}月{message_date.day}日")


def _build_message_list(
    messages, *, members_by_id, references, member_states, expanded_messages, today, key_prefix="",
    pinned_streaming=(),
):
    all_messages = [*messages, *pinned_streaming]
    run_members = {}
    for message in all_messages:
        if message["sender_type"] == "member" and (run_id := message["relay_run_id"]):
            run_members.setdefault(run_id, []).append(message)
    wave_progress = {}
    for run_id, replies in run_members.items():
        if len(replies) == 1 and members_by_id.get(replies[0]["sender_id"], {}).get("is_lead"):
            continue
        counts = Counter(
            "queued" if reply["status"] == "streaming" and reply["tool_hint"] == "排队中" else reply["status"]
            for reply in replies
        )
        summary = [_text("本轮协作", "caption", "muted", shimmer=bool(counts["streaming"]))]
        for status, label, tone in (
            ("completed", "已完成", "muted"), ("queued", "排队中", "muted"),
            ("cancelled", "已停止", "muted"), ("failed", "失败", "danger"),
        ):
            if counts[status]:
                summary.append(_text(f"· {counts[status]} {label}", "caption", tone))
        if counts["streaming"]:
            summary.append({
                "kind": "badge", "label": f'{counts["streaming"]} 进行中', "tone": "info", "dot": True, "pulse": True,
            })
        wave_progress[run_id] = _row(summary, key=f"{key_prefix}relay-wave-{run_id}", gap="xs", wrap=True)

    cards = []
    previous_is_ai = False
    previous_date = None
    for index, message in enumerate(all_messages):
        if index == len(messages):
            cards.append(_row([
                {"kind": "box", "grow": True, "children": [{"kind": "divider"}]},
                {"kind": "badge", "label": f"{len(pinned_streaming)} 条较早回复生成中", "tone": "info", "dot": True, "pulse": True},
                {"kind": "box", "grow": True, "children": [{"kind": "divider"}]},
            ], key="pinned-streaming-banner", align="center", gap="sm", wrap=False))
            previous_is_ai = False
            previous_date = None
        sender_type = message["sender_type"]
        is_ai = sender_type in {"member", "brain"}
        wave = wave_progress.pop(message["relay_run_id"], None)
        message_date = datetime.fromtimestamp(message["created_at_ms"] / 1000).date()
        if message_date != previous_date:
            label = _format_date_label(message["created_at_ms"], today)
            cards.append(_row([
                {"kind": "badge", "label": label, "tone": "muted"},
            ], key=f"{key_prefix}{'pinned-' if index >= len(messages) else ''}date-{message_date.isoformat()}",
                justify="center"))
        elif is_ai and previous_is_ai and not wave:
            cards.append({"kind": "divider", "key": f'msg-divider-{message["id"]}'})
        if wave:
            cards.append(wave)
        sender_id = message["sender_id"] if sender_type == "member" else None
        cards.append(build_message_card(
            message,
            members_by_id.get(sender_id),
            references.get(message["reply_to_msg_id"]),
            member_states.get(execution_key(sender_id, message.get("instance_slot"))),
            expanded=message["id"] in expanded_messages,
        ))
        previous_is_ai = is_ai
        previous_date = message_date
    return cards


def build_history_list(group_id, history, revision, member_names, entries, total, *, has_more_results):
    payload = {"group_id": group_id}
    search = _row([
        {"kind": "input", "key": "history-query", "action_id": f"history_query_{revision}", "grow": True,
         "label": "关键词", "placeholder": "搜索聊天记录", "value": history.query},
        _button("搜索", "history_search", payload=payload, icon="search", icon_only=False,
                include_input_keys=["history-query"], tone="primary", size="sm"),
        *([_button("清空", "history_clear", payload=payload, icon="x", tone="ghost", size="sm")]
          if history.query or history.sender != "all" else []),
    ], wrap=False)
    filters = _row([
        {
            "kind": "select", "key": "history-sender", "action_id": "history_sender",
            "selected": history.sender, "placeholder": "全部发言人",
            "options": [
                {"value": "all", "label": "全部发言人"},
                {"value": "user", "label": "我"},
                {"value": "members", "label": "群成员"},
                *({"value": f"name:{name}", "label": name} for name in member_names),
            ],
        },
        {
            "kind": "segmented", "key": "history-mode", "action_id": "history_mode", "selected": history.mode,
            "options": [{"value": "topics", "label": "按话题"}, {"value": "search", "label": "搜消息"}],
        },
    ], justify="between", wrap=True)

    cards = []
    for entry in entries:
        if history.mode == "topics":
            topic_id = entry["id"]
            row_payload = {**payload, "topic_id": topic_id}
            title = entry["title"]
            timestamp = entry["date_ms"]
            detail = f"{entry['message_count']} 条消息"
            preview = _message_preview(entry["first"], 160) if entry["first"] else "暂无消息"
            key = f"history-topic-{topic_id}"
        else:
            row_payload = {**payload, "topic_id": entry["topic_id"], "msg_id": entry["id"]}
            title = entry["sender_name"]
            timestamp = entry["created_at_ms"]
            detail = entry["topic_label"]
            preview = _message_preview(entry, 160)
            key = f"history-match-{entry['id']}"
        date = datetime.fromtimestamp(timestamp / 1000)
        date_label = date.strftime("%Y-%m-%d" if history.mode == "topics" else "%Y-%m-%d %H:%M")
        details = [
            _text(title, "label"), _text(date_label, "caption", "muted"),
            {"kind": "badge", "label": detail, "tone": "muted"},
        ]
        actions = []
        if history.mode == "topics":
            archived = entry["status"] == "archived"
            details.append(_text("已归档" if archived else "进行中", "caption", "muted"))
            actions.append(_row([_button(
                "恢复并续问" if archived else "继续此话题", "history_continue",
                payload=row_payload, tone="secondary", size="xs", icon_only=False,
            )], justify="end"))
        cards.append({
            "kind": "box", "key": key, "surface": "inset", "padding": "sm", "gap": "xs", "radius": "md",
            "children": [{
                "kind": "box", "gap": "xs", "action_id": "history_open_topic", "payload": row_payload,
                "children": [_row(details, wrap=True), _text(preview, "caption", max_lines=2)],
            }, *actions],
        })
    if not cards:
        cards.append(_text(
            "没有匹配的消息" if history.query or history.sender != "all" else "输入关键词或选择发言人",
            "caption", "muted", align="center",
        ))
    if history.mode == "topics" and len(entries) < total:
        cards.append(_row([_button(
            "加载更多话题", "history_more_topics", payload=payload, icon_only=False, tone="ghost",
        )], justify="center"))
    elif history.mode == "search" and (history.search_offset or has_more_results):
        cards.append(_row([
            _button("上一页", "history_prev_results", payload=payload, icon_only=False, tone="ghost",
                    disabled=history.search_offset == 0),
            _button("下一页", "history_next_results", payload=payload, icon_only=False, tone="ghost",
                    disabled=not has_more_results),
        ], justify="center"))
    return {"kind": "column", "key": "history-modal", "gap": "sm", "children": [search, filters, *cards]}


def build_history_topic(
    group_id, topic, messages, members, references, expanded_messages, *, earlier, later, anchor_id,
):
    payload = {"group_id": group_id}
    cards = [_row([
        _button("返回列表", "history_back", payload=payload, icon="chevron-left", icon_only=False, tone="ghost"),
        _text(topic["title"], "label", truncate=True),
        _text("已归档" if topic["status"] == "archived" else "进行中", "caption", "muted"),
        _button("恢复并续问" if topic["status"] == "archived" else "继续此话题", "history_continue",
                payload={**payload, "topic_id": topic["id"]}, tone="secondary", size="xs", icon_only=False),
    ], gap="sm")]
    if earlier:
        cards.append(_row([_button(
            f"加载更早的消息（剩余 {earlier} 条）", "history_earlier",
            payload={**payload, "cursor": messages[0]["id"]}, icon_only=False, tone="ghost",
        )], justify="center"))
    today = datetime.now().date()
    for card in _build_message_list(
        messages, members_by_id={member["id"]: member for member in members},
        references=references, member_states={}, expanded_messages=expanded_messages, today=today,
    ):
        if anchor_id is not None and card.get("key") == f"msg-{anchor_id}":
            cards.append({
                "kind": "box", "surface": "lane", "tone": "accent", "border": False,
                "padding": "sm", "radius": "md", "children": [_text("搜索命中", "caption", "accent"), card],
            })
        else:
            cards.append(card)
    if not messages:
        cards.append(_text("这个话题还没有消息", "caption", "muted", align="center"))
    if later:
        cards.append(_row([_button(
            f"查看更新的消息（剩余 {later} 条）", "history_later",
            payload={**payload, "cursor": messages[-1]["id"]}, icon_only=False, tone="ghost",
        )], justify="center"))
    return {"kind": "column", "key": "history-topic-view", "gap": "sm", "children": cards}


def _build_filter_bar(group_payload, members, activity, view_mode, member_filter):
    controls = [_row([
        _button(
            label, "set_view_mode", key=f"view-{mode}", payload={**group_payload, "mode": mode},
            tone="secondary" if view_mode == mode else "ghost", size="xs",
        )
        for mode, label in (("all", "全部"), ("main", "主线"))
    ], gap="none", wrap=False)]
    states = {
        (member_id, slot): (status, hint, session_id)
        for member_id, slot, status, hint, session_id in activity
    }
    slots_by_member = {}
    for member_id, slot in states:
        if slot is not None:
            slots_by_member.setdefault(member_id, []).append(slot)
    tones = {"running": "info", "waiting": "warning", "failed": "danger"}
    for member in members:
        member_id = member["id"]
        for slot in (None, *slots_by_member.get(member_id, ())):
            key = execution_key(member_id, slot)
            status, hint, session_id = states.get((member_id, slot), ("idle", None, None))
            selected = (member_id, slot) == member_filter
            name = execution_name(member, slot)
            target = {**group_payload, "member_id": member_id}
            if slot is not None:
                target["instance_slot"] = slot
            actions = []
            if status in tones:
                actions.append({"kind": "dot", "tone": tones[status], "size": 5, "pulse": status == "running"})
            actions.append(_button(
                f"{_preview(name, 24)} · {hint}" if hint else _preview(name, 24), "filter_member",
                key=f"filter-member-{key}", payload=target, tone="secondary" if selected else "ghost", size="xs",
                tooltip=f"{'取消筛选' if selected else '查看'} {name} 的相关消息" + (f" · {hint}" if hint else ""),
            ))
            if session_id and status != "idle":
                actions.append(_button(
                    f"查看 {name} 的原会话", "open_session", payload={"session_id": session_id},
                    icon="external-link", tone="ghost", size="xs",
                ))
            if status in {"running", "waiting"}:
                actions.append(_button(
                    f"停止 {name}", "stop_member", payload=target, icon="square", tone="danger", size="xs",
                ))
            controls.append(_row(actions, key=f"member-status-{key}", gap="none", wrap=False))
    return {
        "kind": "box", "key": "chat-filter-bar", "direction": "row", "align": "center", "wrap": True,
        "padding_x": "md", "padding_y": "xs", "gap": "xs", "children": controls,
    }


def build_composer_send_actions(group, recipient_busy, follow_up_mode):
    send_payload = {"group_id": group["id"], "topic_id": group["topic_id"]}
    send_buttons = []
    if recipient_busy:
        alternate = "queue" if follow_up_mode == "steer" else "steer"
        for mode in (alternate, follow_up_mode):
            primary = mode == follow_up_mode
            label, tooltip, icon = (
                ("插话", "插话（实时纠正或打断续聊）", "arrow-up") if mode == "steer"
                else ("排队", "排队（本轮完成后发送）", "clock")
            )
            send_buttons.append(_button(
                label, "send", key="composer-send" if primary else "composer-send-alternate",
                icon=icon, icon_only=False, tooltip=tooltip, payload={**send_payload, "delivery_mode": mode},
                tone="primary" if primary else "secondary", size="sm", include_input_keys=[COMPOSER_KEY],
            ))
    else:
        send_buttons.append(_button(
            "发送", "send", key="composer-send", icon="arrow-up", payload=send_payload,
            tone="primary", size="sm", include_input_keys=[COMPOSER_KEY],
        ))
    return _row(send_buttons, key="composer-actions", gap="xs", wrap=False)


def build_main_header(
    group, members=(), *, workspace_name="", active=False, active_count=0, popover_visible=False,
):
    root = {
        "kind": "box", "key": "group-header", "direction": "row", "align": "center",
        "justify": "between", "padding_x": "md", "padding_y": "none", "gap": "sm", "wrap": False,
    }
    quota_button = _button(
        "额度面板", "toggle_quota_popover", icon="gauge", size="xs", popover_trigger=True,
        tone="secondary" if popover_visible else "ghost",
    )
    if group is None:
        return {**root, "children": [_text("智能体群聊", "title"), quota_button]}

    group_payload = {"group_id": group["id"], "topic_id": group["topic_id"]}
    overview = []
    if members:
        overview.append(_row([
            {"kind": "avatar", "name": member["display_name"], "size": "xs", "tone": _member_tone(member),
             **({"overlap": True} if index else {})}
            for index, member in enumerate(members[:3])
        ], gap="none", wrap=False))
    overview.append(_text(f"{len(members)} 成员", "caption", "muted", truncate=True))
    header_left = _row([
        _text(group["name"], "title", truncate=True),
        {"kind": "badge", "label": workspace_name or "工作区已移除",
         "tone": "muted", "icon": "folder-closed"},
    ], grow=True, wrap=False)
    header_right = [_button(
        "历史话题", "open_history", payload=group_payload, icon="history", tone="ghost", size="xs",
    ), quota_button]
    if active:
        overview.append({"kind": "dot", "tone": "info", "size": 6, "pulse": True})
        header_right.append(_button(
            "停止话题" if active_count >= 2 else "停止", "stop_group", payload=group_payload,
            icon="square", icon_only=active_count < 2, tone="danger", size="xs",
        ))
    header_right.append({
        "kind": "box", "key": "member-overview", "direction": "row",
        "align": "center", "gap": "xs", "surface": "inset", "radius": "full", "padding_x": "sm", "padding_y": "xs",
        "action_id": "toggle_right_panel", "payload": group_payload, "right_panel_trigger": True,
        "children": overview,
    })
    return {**root, "children": [header_left, _row(header_right, gap="xs", wrap=False)]}


def build_main_view(
    group, members=(), messages=(), *, member_states=None,
    controls=(), composer_revision=0, composer_initial_value="", reply_to=None,
    referenced_messages=None, expanded_messages=(), earlier_count=0, has_later=False, active_control_index=0,
    executions=None, topics=(), topic_states=None, earlier_message=None, reading_revision=0,
    view_mode="all", member_filter=None, hidden_replies=0, activity=(), pinned_streaming=(), queue_items=(),
    recipient_name=None, reply_target=False, recipient_busy=False, follow_up_mode="steer",
):
    root = {"kind": "column", "key": "main-root", "grow": True, "gap": "none"}
    if group is None:
        return {
            **root,
            "align": "center",
            "justify": "center",
            "children": [{
                "kind": "column", "align": "center", "gap": "sm", "children": [
                    _text("还没有群聊", "title"),
                    _button("新建群聊", "new_group", icon="plus", tone="primary"),
                    _button("管理成员模版", "open_member_templates", tone="ghost"),
                ],
            }],
        }

    group_payload = {"group_id": group["id"], "topic_id": group["topic_id"]}
    member_states = member_states or {}
    members_by_id = {member["id"]: member for member in members}
    executions = members if executions is None else executions

    references = referenced_messages or {}
    today = datetime.now().date()
    timeline_header = []
    timeline_footer = []
    if earlier_count > 0:
        timeline_header.append(_row([
            _button(
                f"加载更早的消息（剩余 {earlier_count} 条）", "load_earlier",
                key="load-earlier", payload=group_payload, tone="ghost", size="xs",
            ),
        ], key="load-earlier-row", justify="center"))
    message_cards = _build_message_list(
        messages,
        members_by_id=members_by_id, references=references,
        member_states=member_states, expanded_messages=expanded_messages, today=today,
        pinned_streaming=pinned_streaming,
    )
    if hidden_replies:
        timeline_footer.append(_row([
            _button(
                f"已折叠 {hidden_replies} 条协作回执", "set_view_mode", key="show-collaborative-replies",
                payload={**group_payload, "mode": "all"}, icon="chevron-down", icon_only=False, tone="ghost", size="xs",
            ),
        ], justify="center"))
    if has_later:
        timeline_footer.append(_row([
            _button(
                "返回最新消息", "load_latest",
                key="load-latest", payload=group_payload, tone="ghost", size="xs",
            ),
        ], key="load-latest-row", justify="center"))

    anchor_key = f"group:{group['id']}:{group['topic_id']}"
    if reading_revision:
        anchor_key += f":{reading_revision}"
    timeline = {
        "kind": "chat_timeline", "key": "chat_scroll",
        "anchor_key": anchor_key,
        "stick_to_bottom": not has_later,
        "header": timeline_header, "items": message_cards, "footer": timeline_footer,
    }
    if not (message_cards or timeline_header or timeline_footer):
        title = "还没有消息"
        guidance = "发送消息，或 @成员 发起协作。" if members else "在右侧面板添加成员后，即可发起协作。"
        if member_filter:
            member_id, slot = member_filter
            title = f"{execution_name(members_by_id[member_id], slot)} 暂无本话题消息"
            guidance = None
        timeline["empty_state"] = {
            "kind": "column", "key": "chat-empty", "align": "center", "gap": "sm",
            "children": [
                _text(title, "title", align="center"),
                *([_text(guidance, "caption", "muted", align="center")] if guidance else []),
            ],
        }
    minimap = []
    for loaded, message in [
        *([(False, earlier_message)] if earlier_message else []),
        *((True, message) for message in (*messages, *pinned_streaming)),
    ]:
        if message["sender_type"] == "system":
            continue
        member = members_by_id.get(message["sender_id"], {})
        marker = {
            "id": f'msg-{message["id"]}',
            "preview": f'{message["sender_name"]}：{_message_preview(message, 48)}',
            "accent": message["sender_type"] == "brain" or bool(member.get("is_lead")),
            "substantial": len(message["content"]) >= 160 or bool(message.get("images")),
        }
        if not loaded:
            marker.update(loaded=False, on_jump_unloaded_action_id="load_earlier",
                          on_jump_unloaded_payload=group_payload)
        minimap.append(marker)
    if len(minimap) >= 2:
        timeline["minimap"] = minimap

    placeholder = "输入消息或 @ 提及成员…" if members else "输入消息…"
    if recipient_name:
        verb = "回复" if reply_target else "发给"
        placeholder = f"{verb} {recipient_name}，输入 @ 提及成员…"
    composer = {
        "kind": "chat_composer", "key": COMPOSER_KEY, "input_key": COMPOSER_KEY, "value": composer_initial_value,
        "action_id": f"send:{group['id']}:{group['topic_id']}",
        "placeholder": placeholder, "rows": 1, "max_rows": 5,
        "submit_on_enter": True, "emit_on_change": True, "revision": composer_revision, "allow_images": True,
        "leading_actions": [
            _button("添加图片", icon="image", tone="ghost", size="xs", pick_images_for_key=COMPOSER_KEY),
        ],
        "trailing_actions": [build_composer_send_actions(group, recipient_busy, follow_up_mode)],
    }
    if controls:
        composer.update(
            controls=[_composer_control(control) for control in controls],
            active_control_index=active_control_index % len(controls),
            next_control_action_id="next_control", next_control_payload=group_payload,
        )
    if queue_items:
        items = []
        paused_sessions = set()
        for item in queue_items:
            queued_id, target, trigger = item["queued_id"], item["target"], item["trigger"]
            if trigger:
                image_count = len(trigger.get("images") or ())
                preview = _preview(_display_content(trigger), 80) or "图片消息"
            else:
                image_count = item.get("host_image_count", 0)
                preview = _preview(item.get("host_text", ""), 80) or (
                    "图片消息" if image_count else "原会话中的消息"
                )
            row = {
                "id": queued_id, "target": target, "preview": preview, "image_count": image_count,
                "remove_action_id": "cancel_queued", "remove_payload": {**group_payload, "queued_id": queued_id},
            }
            if item.get("paused") and item["session_id"] not in paused_sessions:
                session_id = item["session_id"]
                paused_sessions.add(session_id)
                row.update(paused_hint="队列已暂停", resume={
                    "label": "继续排队", "action_id": "resume_queue",
                    "payload": {**group_payload, "session_id": session_id},
                })
            items.append(row)
        composer["queue"] = {"title": f"{'待发送' if paused_sessions else '排队中'} · {len(items)}", "items": items}
    if reply_to:
        preview = _message_preview(reply_to)
        label = (f"回复：{preview}" if reply_to["sender_type"] == "user"
                 else f'回复 {reply_to["sender_name"]} · {preview}')
        composer["reply_to"] = {"label": label, "cancel_action_id": "cancel_reply", "cancel_payload": group_payload}
    if members:
        items = []
        for member in members:
            model = member_states.get(member["id"], {}).get("model") or member.get("model")
            item = {"value": member["display_name"], "label": member["display_name"], "tone": _member_tone(member)}
            details = [model] if model else []
            maximum = member.get("max_concurrency", 1)
            if maximum > 1:
                details.append(f"最多 {maximum} 个任务")
            if details:
                item["detail"] = " · ".join(details)
            if member.get("is_lead"):
                item["badge"] = "Lead"
            items.append(item)
            if maximum > 1:
                for instance in executions:
                    if instance["id"] != member["id"] or not instance["session_id"]:
                        continue
                    slot = instance["instance_slot"]
                    name = execution_name(instance, slot)
                    state = member_states.get(execution_key(instance["id"], slot), {})
                    items.append({"value": name, "label": name, "tone": _member_tone(instance),
                                  "detail": state.get("status_hint") or "已有会话"})
        items.append({"value": "all", "label": "全体成员", "detail": f"依次通知 {len(members)} 位成员"})
        composer["completions"] = [{"trigger": "@", "title": "提及群成员", "items": items}]

    topic_states = topic_states or {}
    tabs = []
    for topic in topics:
        topic_id, title = topic["id"], topic["title"]
        selected = topic_id == group["topic_id"]
        payload = {**group_payload, "topic_id": topic_id}
        tone, _ = topic_states.get(topic_id, (None, False))
        status = {"warning": "待审批或待回答", "info": "运行中"}.get(tone)
        unread = topic["unread_count"] if not selected else 0
        tooltip = " · ".join(filter(None, (title, status, f"{unread} 条未读" if unread else None)))
        contents = []
        if tone:
            contents.append({"kind": "dot", "tone": tone, "size": 6, "pulse": tone == "info"})
        contents.append(_button(
            _preview(title, 18), "select_topic", payload=payload, tooltip=tooltip,
            tone="secondary" if selected else "ghost", icon_only=False, size="xs",
        ))
        if unread:
            contents.append({"kind": "badge", "label": str(unread), "tone": "danger"})
        if selected:
            contents.extend([
                _button("重命名话题", "rename_topic", payload=payload, icon="pencil", tone="ghost", size="xs"),
                _button("归档话题", "archive_topic", payload=payload, icon="archive", tone="ghost", size="xs"),
            ])
        tabs.append({
            "kind": "box", "key": f"topic-tab-{topic_id}", "direction": "row",
            "align": "center", "fit_content": True, "wrap": False, "gap": "xs", "padding_x": "xs",
            "min_width": 148 if selected else 100,
            "radius": "sm", **({"surface": "inset"} if selected else {}), "children": contents,
        })
    children = [{
        "kind": "box", "key": "topic-tab-bar", "direction": "row", "align": "center",
        "padding_x": "sm", "padding_y": "xs", "gap": "sm", "wrap": False,
        "children": [
            {"kind": "scroll", "key": "topic-tabs", "direction": "horizontal", "grow": True,
             "children": tabs},
            _button("新建并行话题", "new_topic", payload=group_payload, icon="plus", tone="ghost", size="xs"),
        ],
    }, {"kind": "divider"}]
    if sum(writable for _, writable in topic_states.values()) >= 2:
        children.append({
            "kind": "box", "key": "topic-workspace-conflict", "padding_x": "md", "padding_y": "xs",
            "children": [_text("多个话题正在使用可写成员，注意同一工作区的文件修改冲突。", "caption", "warning")],
        })
    if members:
        children.extend([_build_filter_bar(group_payload, members, activity, view_mode, member_filter), {"kind": "divider"}])
    children.extend([timeline, composer])
    return {**root, "children": children}


def _compact(tokens):
    if tokens is None:
        return MISSING
    for divisor, suffix in ((1_000_000_000, "B"), (1_000_000, "M"), (1_000, "k")):
        if tokens >= divisor:
            return f"{tokens / divisor:.1f}".rstrip("0").rstrip(".") + suffix
    return str(tokens)


def _quota_risk(percent):
    if percent is None:
        return "muted"
    if percent >= 95:
        return "danger"
    return "warning" if percent > 80 else "info"


def _progress(label, value, percent, tone):
    if percent is None:
        return {
            "kind": "key_value",
            "items": [{"key": label, "value": value, "tone": tone}],
        }
    return {
        "kind": "progress",
        "label": label,
        "value": max(0, min(1, percent / 100)),
        "value_label": value,
        "tone": tone,
    }


def _duration(minutes):
    days, remainder = divmod(minutes, 24 * 60)
    hours, minutes = divmod(remainder, 60)
    return " ".join(
        f"{value} {unit}"
        for value, unit in ((days, "天"), (hours, "小时"), (minutes, "分"))
        if value
    ) or "0 分"


def _limit_label(limit):
    minutes = limit.get("window_minutes")
    label = (limit.get("label") or "").strip()
    if " · " in label:
        group, suffix = label.split(" · ", 1)
        if suffix in GENERIC_LIMIT_LABELS and minutes:
            return f"{group} · {_duration(minutes)}"
        return label
    return _duration(minutes) if minutes else label or "额度窗口"


def _limit_value(limit):
    if limit.get("reached"):
        return "已触顶"
    percent = limit.get("used_percent")
    if percent is not None:
        return f"{percent:.0f}%"
    used, total = limit.get("used"), limit.get("limit")
    if used is not None or total is not None:
        value = f"{_compact(used)} / {_compact(total)}"
        return f"{value} {limit['unit']}" if limit.get("unit") else value
    return MISSING


def _quota_panel(account, limits):
    state = account.get("state")
    if state != "ok":
        status = {
            "unsupported": MISSING,
            "signed_out": "未登录",
            "error": account.get("message") or "获取额度失败",
        }.get(state, "尚未获取")
        return [_text(status, "caption", "warning" if state == "error" else "muted", max_lines=1)]

    plan_label = (account.get("plan") or {}).get("label")
    items = [{"kind": "key_value", "items": [{"key": "套餐", "value": plan_label}]}] if plan_label else []
    if not limits:
        return [*items, _text(f"额度{MISSING}", "caption", "muted", max_lines=1)]
    now = time.time() * 1000
    for limit in limits:
        percent = limit.get("used_percent")
        resets = limit.get("resets_at_ms")
        if resets is None:
            reset_label = f"重置时间{MISSING}"
            if percent == 0 and not limit.get("reached"):
                reset_label = "尚未使用（未开始计时）"
        elif resets > now:
            reset_label = f"{_duration(math.ceil((resets - now) / 60_000))}后重置"
        else:
            reset_label = "已到重置时间"
        items.append({
            "kind": "column", "gap": "xs", "children": [
                _progress(_limit_label(limit), _limit_value(limit), percent,
                         "danger" if limit.get("reached") else _quota_risk(percent)),
                _text(reset_label, "caption", "muted", max_lines=1),
            ],
        })
    return items


def build_quota_popover(title, position, total, account, limits):
    header = {
        "kind": "box", "direction": "row", "align": "center", "gap": "xs",
        "children": [
            {"kind": "box", "direction": "row", "width": 48, "children": [
                _button("‹", "quota_page_prev", tone="ghost", size="xs", tooltip="上一页"),
            ]},
            {"kind": "box", "grow": True, "children": [
                _text(f"{title} · {position}/{total}", "caption", align="center", max_lines=1),
            ]},
            {"kind": "box", "direction": "row", "justify": "end", "gap": "none", "width": 48, "children": [
                _button("刷新额度", "refresh_quota", icon="refresh-cw", tone="ghost", size="xs"),
                _button("›", "quota_page_next", tone="ghost", size="xs", tooltip="下一页"),
            ]},
        ],
    }
    content = (_quota_panel(account, limits) if account is not None
               else [_text("暂无执行器", "caption", "muted", max_lines=1)])
    return {"kind": "box", "min_height": 168, "gap": "xs", "children": [header, *content]}


def _workspace_options(workspaces):
    return [
        {"value": workspace["id"], "label": workspace["name"]}
        for workspace in sorted(workspaces.values(), key=lambda item: item["name"].casefold())
    ]


def group_dialog(workspaces, workspace_id=None):
    options = _workspace_options(workspaces)
    if workspace_id not in workspaces:
        workspace_id = options[0]["value"] if options else None
    return {
        "title": "新建群聊", "submit_label": "创建",
        "fields": [
            {"key": "name", "label": "群名", "kind": "text", "required": True, "default": ""},
            {"key": "workspace_id", "label": "绑定工作区", "kind": "select", "required": True,
             "default": workspace_id, "options": options},
            {"key": "description", "label": "群简介", "kind": "textarea", "default": ""},
        ],
    }


UNAVAILABLE_MODEL_MESSAGE = "当前模型不可用，请选择可用模型"
UNAVAILABLE_SERVICE_TIER_MESSAGE = "所选模型不支持该速度档位，请选择可用档位或切换为默认值"


def is_model_unavailable(runner, model):
    detected = runner.get("detected_models")
    return bool(runner.get("available") and model and detected and model not in detected)


THINKING_STRENGTH = {
    level: rank for rank, level in enumerate(("minimal", "low", "medium", "high", "xhigh", "max", "ultra"))
}
MISSING_MAX_THINKING_MESSAGE = "请选择最大思考程度"


def member_thinking_levels(runner, model):
    levels = runner.get("model_thinking_levels", {}).get(
        model or runner.get("default_model"), runner.get("thinking_levels", ()),
    )
    # 自定义档位保持原位，仅重排有标准强度的档位。
    standard = iter(sorted((level for level in levels if level.casefold() in THINKING_STRENGTH),
                           key=lambda level: THINKING_STRENGTH[level.casefold()]))
    return tuple(next(standard) if level.casefold() in THINKING_STRENGTH else level for level in levels)


def member_max_thinking_level(runner, model, configured):
    levels = member_thinking_levels(runner, model)
    if not levels:
        return None
    if configured is not None:
        key = configured.casefold()
        if existing := next((level for level in levels if level.casefold() == key), None):
            return existing
        rank = THINKING_STRENGTH.get(key)
        if rank is not None:
            for level in reversed(levels):
                strength = THINKING_STRENGTH.get(level.casefold())
                if strength is not None and strength <= rank:
                    return level
    default = (runner.get("default_thinking_level") or "").casefold()
    return next((level for level in levels if level.casefold() == default),
                levels[-1] if configured is None else levels[0])


def clamp_thinking_level(level, maximum, levels):
    if not level or maximum is None:
        return None
    level = level.casefold()
    rank = THINKING_STRENGTH.get(level)
    maximum_rank = THINKING_STRENGTH.get(maximum.casefold())
    if rank is not None and maximum_rank is not None and rank > maximum_rank:
        return maximum
    requested = next((option for option in levels if option.casefold() == level), None)
    if requested is not None:
        return requested if levels.index(requested) <= levels.index(maximum) else maximum
    return None


def member_service_tiers(runner, model):
    return runner.get("model_service_tiers", {}).get(
        model or runner.get("default_model"), runner.get("service_tiers", ()),
    )


def is_service_tier_unavailable(runner, model, service_tier):
    return service_tier is not None and all(
        option["id"] != service_tier for option in member_service_tiers(runner, model)
    )


def member_default_service_tier(runner, model):
    options = member_service_tiers(runner, model)
    return next((tier for tier in (
        runner.get("model_default_service_tiers", {}).get(model or runner.get("default_model")),
        runner.get("default_service_tier"),
    ) if any(option["id"] == tier for option in options)), None)


def _service_tier_label(runner, model, tier):
    if tier is None or tier == member_default_service_tier(runner, model):
        return None
    return next((option["label"] for option in member_service_tiers(runner, model) if option["id"] == tier), None)


def _field(label, control):
    return {
        "kind": "column", "gap": "xs",
        "children": [_text(label, "label"), control],
    }


def _build_member_form(group, form, runners, revision, saved=None, state=None, *, template=False, templates=()):
    form_id = form.get("id")
    runner_id = form.get("runner_id")
    runner = runners.get(runner_id, {})
    available = bool(runner.get("available"))
    model = form.get("model")
    thinking_level = form.get("thinking_level")
    service_tier = form.get("service_tier")
    same_runner_model = saved is not None and (runner_id, model) == (saved["runner_id"], saved["model"])
    same_config = same_member_selection(form, saved)
    missing_model = is_model_unavailable(runner, model)
    missing_service_tier = is_service_tier_unavailable(runner, model, service_tier)
    levels = member_thinking_levels(runner, model)
    missing_maximum = bool(levels and not thinking_level)
    payload = {"group_id": group["id"]} if group and not template else {}
    if form_id and not template:
        payload["member_id"] = form_id
    if template:
        heading = "编辑成员模版" if form_id else "新建成员模版"
        name_label, placeholder = "模版名称", "如：代码审查"
        cancel_action, save_action = "cancel_template_form", "save_member_template"
    else:
        heading = "编辑成员" if form_id else "添加群成员"
        name_label, placeholder = "显示名", "如：规划者、执行者"
        cancel_action, save_action = "cancel_member_form", "save_member"
    fields = [_row([
        _text(heading, "title"),
        _button("返回", cancel_action, payload=payload, icon="arrow-left",
                tone="ghost", size="xs"),
    ], justify="between", wrap=False)]
    if not template and not form_id:
        manage = _button("管理模版", "open_member_templates", tone="ghost", size="xs")
        fields.append({
            "kind": "column", "key": "member-template-picker", "gap": "xs", "children": [
                _row([_text("从模版选择", "label"), manage], justify="between") if templates else manage,
                _row([
                    _button(item["name"], "apply_member_template", tone="secondary", size="xs",
                            key=f"apply-template-{item['id']}", payload={**payload, "template_id": item["id"]})
                    for item in templates
                ], gap="xs"),
            ],
        })
    # Input 用 action_id 切换编辑对象，普通重渲染继续保留宿主输入缓存。
    fields.append(_field(name_label, {
        "kind": "input", "key": "mf_display_name", "label": name_label,
        "placeholder": placeholder,
        "value": form.get("display_name", ""),
        "action_id": f"mf_text_{revision}",
    }))
    fields.append(_field("模型与最大思考程度", {
        "kind": "model_picker", "key": "mf_model_picker", "action_id": "mf_model_picker",
        "runner_id": runner_id, "model": model, "thinking_level": thinking_level, "service_tier": service_tier,
        "allow_runner_switch": True,
        "allow_default": not any(item.get("available") and item.get("detected_models") for item in runners.values()),
        "full_width": True,
        "placeholder": "选择执行器与模型", "payload": payload,
    }))
    if not available:
        note = "当前执行器不可用" if runner_id else "请先配置可用的执行器"
        fields.append(_text(note, "caption", "warning"))
    elif missing_model:
        fields.append(_text(UNAVAILABLE_MODEL_MESSAGE, "caption", "warning"))
    if missing_service_tier:
        fields.append(_text(UNAVAILABLE_SERVICE_TIER_MESSAGE, "caption", "warning"))
    if missing_maximum:
        fields.append(_text(MISSING_MAX_THINKING_MESSAGE, "caption", "warning"))
    elif available and not missing_model and thinking_level and thinking_level not in levels:
        fields.append(_text("所选模型不支持该思考档位", "caption", "warning"))
    permission_mode = form["permission_mode"]
    fields.extend([
        {"kind": "textarea", "key": "mf_role_prompt", "action_id": "mf_role_prompt",
         "label": "角色说明", "value": form.get("role_prompt", ""), "rows": 3, "max_rows": 5,
         "emit_on_change": False, "revision": revision},
        {"kind": "switch", "key": "mf_is_lead", "action_id": "mf_is_lead",
         "label": "设为群 Lead", "checked": bool(form.get("is_lead"))},
        _field("执行权限", {
            "kind": "select", "key": "mf_permission_mode", "action_id": "mf_permission_mode",
            "options": [
                {"value": mode or "global", "label": label}
                for mode, (label, _) in PERMISSION_PRESENTATION.items()
                if mode != "cli_default" or mode == permission_mode
            ],
            "selected": permission_mode or "global",
        }),
        *([_text("在支持的执行器中可免审批读写工作区外目录，例如 /Applications/。", "caption", "warning")]
          if permission_mode == "full_access" else []),
        {"kind": "switch", "key": "mf_allow_multi", "action_id": "mf_allow_multi",
         "label": "允许同时执行多个任务", "checked": form.get("max_concurrency", 1) > 1},
    ])
    if form.get("max_concurrency", 1) > 1:
        fields.append(
            _field("最大同时任务数", {
                "kind": "segmented", "key": "mf_max_concurrency", "action_id": "mf_max_concurrency",
                "options": [{"value": str(limit), "label": str(limit)} for limit in range(2, 6)],
                "selected": str(form["max_concurrency"]), "full_width": True,
            }),
        )
    actions = []
    if not template and saved and saved["session_id"]:
        actions.extend([
            _button("重置会话", "reset_member", payload=payload, icon="rotate-cw", tone="ghost",
                    disabled=state.get("status") in {"running", "waiting"}),
            {"kind": "spacer", "size": "flex"},
        ])
    can_save = not missing_maximum and (same_config or not missing_service_tier and (
        bool(runner_id) if template else available and (same_runner_model or not missing_model)
    ))
    fields.extend([
        {"kind": "divider"},
        _row([
            *actions,
            _button("取消", cancel_action, payload=payload, icon="close", tone="ghost"),
            _button("保存", save_action, payload=payload, icon="check", tone="primary",
                    include_input_keys=["mf_display_name", "mf_role_prompt"],
                    disabled=bool(form.get("saving")) or not can_save),
        ], justify="end", wrap=False),
    ])
    return {"kind": "column", "key": "panel-template-form" if template else "panel-member-form",
            "gap": "sm", "children": fields}


def _build_group_settings(group, workspaces, draft, revision, topic_count):
    payload = {"group_id": group["id"], "topic_id": group["topic_id"]}
    workspace_id = group["workspace_id"]
    workspace_options = _workspace_options(workspaces)
    if workspace_id not in workspaces:
        workspace_options.insert(0, {"value": workspace_id, "label": "当前工作区已移除"})
    summary = group["summary"]
    return {
        "kind": "column", "key": "panel-group-settings", "gap": "sm",
        "children": [
            _field("群名", {
                "kind": "input", "key": "gs_name", "label": "群名", "value": group["name"],
                "action_id": f"gs_text_{revision}",
            }),
            _field("绑定工作区", {
                "kind": "select", "key": "gs_workspace", "action_id": "gs_workspace",
                "selected": draft.get("workspace_id", workspace_id),
                "options": workspace_options, "placeholder": "请选择工作区",
            }),
            {"kind": "textarea", "key": "gs_desc", "action_id": "gs_desc", "label": "群简介",
             "value": group["description"], "rows": 3, "max_rows": 5, "emit_on_change": False,
             "revision": revision},
            *([{
                "kind": "box", "surface": "inset", "radius": "md", "padding": "sm", "gap": "xs",
                "children": [
                    _row([
                        _text("当前话题摘要", "label"),
                        _button("清空摘要", "clear_summary", payload=payload, icon="trash-2", tone="ghost", size="xs"),
                    ], justify="between", wrap=False),
                    {"kind": "markdown", "key": "group-summary", "content": summary},
                ],
            }] if summary else []),
            _row([
                _button("查看聊天记录", "open_history", payload=payload, icon="messages-square",
                        icon_only=False, tone="secondary"),
                _text(f"共 {topic_count} 个话题", "caption", "muted"),
            ], justify="between", wrap=True),
            {"kind": "divider"},
            _row([
                _button("归档此群", "archive_group", payload=payload, icon="folder-closed", tone="danger"),
                _button("保存更改", "save_group_settings", payload=payload, icon="check", tone="primary",
                        include_input_keys=["gs_name", "gs_desc"]),
            ], justify="between", wrap=False),
        ],
    }


def build_right_panel(
    group, members=(), *, workspaces=None, runners=None, member_states=None, tab="members",
    member_form=None, group_settings=None, revision=0, token_total=None, context_warn_percent=70, executions=(),
    templates=(), topic_count=0,
):
    children = []
    panel = {"kind": "column", "key": "right-panel-root", "gap": "md", "children": children}
    runners = runners or {}
    tabs = {
        "kind": "segmented", "key": "panel-tab", "action_id": "switch_panel_tab",
        "options": [
            {"value": "members", "label": f"成员 ({len(members)})"},
            {"value": "settings", "label": "设置"},
        ],
        "selected": tab, "full_width": True,
    }
    if group and tab == "members" and member_form is None:
        children.append(_row([
            {"kind": "box", "grow": True, "children": [tabs]},
            _button("添加成员", "add_member", payload={"group_id": group["id"]},
                    icon="plus", tone="ghost", size="xs"),
        ], gap="xs", wrap=False))
    else:
        children.append(tabs)
    if group is None:
        children.append(_text("先在左侧选择一个群聊", "caption", "muted", align="center"))
        return panel
    if tab == "settings":
        children.append(_build_group_settings(group, workspaces or {}, group_settings or {}, revision, topic_count))
        return panel
    member_states = member_states or {}
    if member_form is not None:
        member_id = member_form.get("id")
        member = next((item for item in members if item["id"] == member_id), None)
        children.append(_build_member_form(
            group, member_form, runners, revision, member, member_states.get(member_id, {}),
            templates=templates,
        ))
        return panel

    if token_total is not None:
        children.append(_row([
            _text("本群累计 Token", "caption", "muted"),
            _text(f"{token_total:,}", "mono", "muted"),
        ], key="group-token-total", justify="between"))
    for index, member in enumerate(members):
        member_id = member["id"]
        state = member_states.get(member_id, {})
        name = member["display_name"]
        session_id = member["session_id"]
        context = state.get("context_percent")
        busy = state.get("status") in {"running", "waiting"}
        maximum = member.get("max_concurrency", 1)
        payload = {"group_id": group["id"], "topic_id": group["topic_id"], "member_id": member_id}
        heading = [
            {"kind": "avatar", "name": name, "size": "xs", "tone": _member_tone(member)},
            {"kind": "box", "grow": True, "children": [_text(name, "label", truncate=True)]},
        ]
        if member["is_lead"]:
            heading.append(_text("Lead", "caption", "accent"))
        if hint := state.get("status_hint"):
            tone = {"running": "info", "waiting": "warning"}.get(state["status"], "muted")
            running = state["status"] == "running"
            heading.extend([
                {"kind": "dot", "tone": tone, "size": 5, "pulse": running},
                _text(hint, "caption", "muted", shimmer=running),
            ])
        permission_label, permission_tone = PERMISSION_PRESENTATION[member["permission_mode"]]
        runner = runners.get(member["runner_id"], {})
        model = member["model"] or state.get("model") or runner.get("default_model")
        thinking = member_max_thinking_level(runner, model, member["thinking_level"]) or member["thinking_level"]
        model_summary = f"{runner.get('display_name', member['runner_id'])} · {model or '默认模型'}"
        card = [_row(heading, gap="xs", wrap=False), _text(model_summary, "mono", "muted", truncate=True)]
        details = []
        if thinking:
            details.append(f"最大 {thinking}")
        if tier := _service_tier_label(runner, member["model"], member["service_tier"]):
            details.append(tier)
        if details:
            card.append(_text(" · ".join(details), "mono", "muted", max_lines=2))
        if maximum > 1:
            for instance in executions:
                if instance["id"] != member_id:
                    continue
                slot = instance["instance_slot"]
                key = execution_key(member_id, slot)
                instance_state = member_states.get(key, {})
                instance_busy = instance_state.get("status") in {"running", "waiting"}
                busy |= instance_busy
                if not instance["session_id"] and not instance_busy:
                    continue
                instance_payload = {**payload, "instance_slot": slot}
                instance_context = instance_state.get("context_percent")
                hint, tone = "空闲", "muted"
                if instance_busy:
                    hint = instance_state["status_hint"]
                    tone = "warning" if instance_state["status"] == "waiting" else "info"
                elif instance_context is not None:
                    hint = f"上下文 {instance_context:.0f}%"
                    if instance_context > context_warn_percent:
                        tone = "warning"
                card.append(_row([
                    {"kind": "box", "grow": True, "children": [
                        _text(execution_name(instance, slot), "caption", "muted", truncate=True),
                    ]},
                    _text(hint, "caption", tone),
                    _button("停止" if instance_busy else "重置", "stop_member" if instance_busy else "reset_member",
                            payload=instance_payload, tone="ghost", size="xs",
                            icon="square" if instance_busy else "rotate-cw"),
                ], key=f"panel-instance-{key}", gap="xs", wrap=False))
        elif session_id and context is not None:
            card.append(_text(f"上下文占用 {context:.0f}%", "caption",
                              "warning" if context > context_warn_percent else "muted"))
        access = f"{permission_label} · 并发 ×{maximum}" if maximum > 1 else permission_label
        actions = [
            {"kind": "box", "grow": True, "children": [
                _text(access, "caption", "warning" if permission_tone == "warning" else "muted", truncate=True),
            ]},
            _button("编辑", "edit_member", payload=payload, icon="pencil", tone="ghost", size="xs"),
            _button("存为模版", "save_member_as_template", payload=payload, icon="copy", tone="ghost", size="xs"),
            _button("移除", "remove_member", payload=payload, icon="trash-2", tone="ghost", size="xs", disabled=busy),
        ]
        card.append(_row(actions, gap="xs", wrap=False))
        if index:
            children.append({"kind": "divider", "key": f"panel-divider-{member_id}"})
        children.append({
            "kind": "column", "key": f"panel-member-{member_id}", "gap": "xs", "children": card,
        })
    return panel


def build_templates_modal(templates, runners, form, revision):
    if form is not None:
        saved = next((item for item in templates if item["id"] == form.get("id")), None)
        return _build_member_form(None, form, runners, revision, saved, template=True)
    children = [_row([_button("新建模版", "add_member_template", tone="secondary", size="xs")], justify="end")]
    if not templates:
        children.append(_text("还没有成员模版", "caption", "muted", align="center"))
    for template in templates:
        template_id = template["id"]
        payload = {"template_id": template_id}
        runner = runners.get(template["runner_id"], {})
        model = template["model"] or runner.get("default_model")
        thinking = member_max_thinking_level(runner, model, template["thinking_level"]) or template["thinking_level"]
        details = [runner.get("display_name", template["runner_id"]), model or "默认模型"]
        if thinking:
            details.append(f"最大 {thinking}")
        if tier := _service_tier_label(runner, model, template["service_tier"]):
            details.append(tier)
        tags = []
        if template["is_lead"]:
            tags.append({"kind": "badge", "label": "Lead", "tone": "accent"})
        permission_label, permission_tone = PERMISSION_PRESENTATION[template["permission_mode"]]
        tags.extend([
            {"kind": "badge", "label": permission_label, "tone": permission_tone},
            {"kind": "badge", "label": f"×{template['max_concurrency']}", "tone": "info"},
        ])
        children.append({
            "kind": "box", "key": f"panel-template-{template_id}", "surface": "surface", "border": True,
            "radius": "lg", "padding": "sm", "gap": "xs", "children": [
                _text(template["name"], "label", truncate=True),
                _text(" · ".join(details), "mono", "muted", max_lines=2),
                _row(tags, gap="xs"),
                *([_text(_preview(template["role_prompt"]), "caption", "muted", max_lines=2)]
                  if template["role_prompt"].strip() else []),
                _row([
                    _button("编辑模版", "edit_member_template", payload=payload, icon="pencil", tone="ghost", size="xs"),
                    _button("删除模版", "delete_member_template", payload=payload, icon="trash-2", tone="ghost", size="xs"),
                ], justify="end", gap="xs"),
            ],
        })
    return {"kind": "column", "key": "templates-modal", "gap": "sm", "children": children}
