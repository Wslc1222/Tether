"""群聊的 GPUI 声明式界面，由 Tether 宿主渲染。"""

import re
from collections import Counter
from datetime import datetime
from heapq import heappop, heappush
from math import ceil, cos, dist, hypot, pi, sin
from zlib import crc32

import avatars

from store import execution_key, execution_name, same_member_selection


COMPOSER_KEY = "composer_input"
QUICK_KEY = "canvas_input"
ROSTER_PAGE_SIZE = 8
CANVAS_NAME_WIDTH = 76
CANVAS_NAME_HEIGHT = 18
CANVAS_NAME_GAP = 5
CARD_STYLE = {
    "bg": "$surface.elevated", "border_color": "$border.highlight", "border_width": 1,
    "radius": 14, "inner_highlight": True, "elevation": "card",
}
INTERACTIVE_STYLE = {
    "hover": {"bg": "$tint.soft", "elevation": "raised", "translate_y": -1},
    "active": {"bg": "$tint.selected", "translate_y": 0},
    "transition": {"duration": "fast", "easing": "ease"},
}
IDENTITY_TONES = ("info", "accent", "success", "bot")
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


def _identity(member, sender_type="member"):
    """同一成员在消息、筛选、提及与面板中共用身份色。模版复制后只保留显示名。"""
    if sender_type == "bot":
        return "bot", "Bot", "bot"
    if member.get("is_lead"):
        return "accent", "Lead", "layers"
    name = member.get("display_name", "").casefold()
    if any(role in name for role in ("验收", "测试", "tester")):
        return "success", "验收", "circle-check"
    if any(role in name for role in ("审查", "审核", "评审", "review")):
        return "success", "审核", "scan-search"
    if any(role in name for role in ("执行", "开发", "实现", "executor", "developer")):
        return "info", "执行", "square-terminal"
    if any(role in name for role in ("原型", "设计", "design")):
        return "bot", "设计", "sparkles"
    return "muted", "成员", "message-square-code"


def _portrait(item, name, size, tone, *, scope="member", overlap=False):
    fallback_name = item.get("display_name") or item.get("name") or name
    config = item.get("avatar") or avatars.default(scope, fallback_name, item.get("id", ""))
    return {"kind": "avatar", "name": name, "shape": "squircle", "size": size, "tone": tone,
            **config, **({"overlap": True} if overlap else {})}


def _sender_avatar(member, fallback_id, *, scope="member", name=""):
    fallback_name = member.get("display_name") or member.get("name") or name
    config = member.get("avatar") or avatars.default(scope, fallback_name, fallback_id)
    return {"avatar_shape": "squircle", **{f"avatar_{key}": value for key, value in config.items()}}


def _avatar_editor(form, revision):
    payload = {"revision": revision}
    options = [{"value": value, "label": label} for value, label in avatars.VARIANTS.items()]
    config = form["avatar"]
    controls = [
        _row([
            {"kind": "select", "key": "avatar-style", "action_id": "avatar_variant",
             "options": options, "selected": config["variant"]},
            _button("⚄", "avatar_roll", tooltip="随机换一个", payload=payload, size="sm", tone="ghost"),
        ], gap="xs", wrap=False),
        _button("选择本机图片", "avatar_pick", payload=payload, icon="image", icon_only=False, size="xs", tone="secondary"),
    ]
    if config.get("src"):
        controls.append(_button("恢复生成头像", "avatar_restore", payload=payload, size="xs", tone="ghost"))
    return _row([
        _portrait(form, "头像预览", 64, "accent"),
        {"kind": "column", "grow": True, "gap": "xs", "children": controls},
    ], key="avatar-editor", wrap=False)


def build_left_sidebar(groups, workspaces, selected_group_id, active_group_ids, template_count, query=""):
    grouped = {}
    needle = query.strip().casefold()
    for group in groups:
        if needle and not any(needle in (group.get(field) or "").casefold()
                              for field in ("name", "description", "summary", "last_message_sender", "last_message_preview")):
            continue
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
                "kind": "box", "key": f"group-{group_id}", "padding": "xs", "gap": "xs",
                "node_style": {"radius": 10, "padding": [6, 7], "hover": {"bg": "$tint.soft"},
                               **({"bg": "$tint.selected"} if selected else {})},
                "direction": "row", "align": "center", "radius": "md", "border": False,
                **({"surface": "accent", "tone": "accent"} if selected else {}),
                "action_id": "select_group", "payload": {"group_id": group_id},
                "children": [
                    _portrait(group, group["name"], 32, IDENTITY_TONES[crc32(group_id.encode()) % len(IDENTITY_TONES)],
                              scope="group"),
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
        sections.append({
            "kind": "column", "key": f"workspace-{workspace_id}", "gap": "xs", "children": rows,
        })
    return {
        "kind": "column",
        "key": "sidebar-root",
        "gap": "sm",
        "children": [
            {"kind": "column", "key": "sidebar-header", "gap": "sm", "children": [
                _row([
                    _text("群聊", "label"),
                    _row([
                        _button(f"成员模版 ({template_count})", "open_member_templates",
                                icon="layers", tone="ghost", size="xs"),
                        _button("新建群聊", "new_group", icon="plus", tone="ghost", size="xs"),
                    ], gap="xs", wrap=False),
                ], justify="between", wrap=False),
                {"kind": "textarea", "key": "group-search", "rows": 1, "max_rows": 1,
                 "emit_on_change": True, "submit_on_enter": True, "action_id": "search_groups",
                 "placeholder": "筛选群聊或最新动态…", "value": query},
            ]},
            *([_text("没有匹配的群聊", "caption", "muted")] if needle and not sections else []),
            *sections,
        ],
    }


def build_message_card(message, member=None, reply_to=None, member_state=None, *, expanded=False, previous_id=None):
    message_id = message["id"]
    sender_type = message["sender_type"]
    blocks = []
    card = {"kind": "chat_message", "blocks": blocks, "key": f"msg-{message_id}", "actions_visibility": "hover"}
    if sender_type == "system":
        card["role"] = "system"
        if message["content"].strip():
            blocks.append({"kind": "text", "key": "body", "text": _display_content(message)})
        if message["sender_name"] == "群聊看门狗":
            card.update(appearance="warning", sender={"name": "群聊看门狗", "icon": "circle-alert", "avatar_shape": "squircle"})
        return card

    group_payload = {"group_id": message["group_id"]}
    content = message["content"] if message["content"].strip() else ""
    sender = message["sender_name"] or ("Bot" if sender_type == "bot" else "成员")
    images = [
        {"path": image["path"], "media_type": image["media_type"], "alt": image.get("filename") or "图片"}
        for image in message.get("images", ())
    ]
    timestamp = datetime.fromtimestamp(message["created_at_ms"] / 1000).strftime("%H:%M")
    reply_button = _button(
        "回复", "reply", payload={**group_payload, "msg_id": message_id}, icon="reply", icon_only=False,
        tone="ghost", size="xs",
    )
    quoted_id = message["reply_to_msg_id"]
    if quoted_id and quoted_id != previous_id:
        origin = reply_to["sender_name"] if reply_to else f"消息 #{quoted_id}"
        quote = _message_preview(reply_to) if reply_to else origin
        if reply_to and reply_to["sender_type"] != "user":
            quote = f"{origin} · {quote}"
        blocks.append({"kind": "quote", "label": quote})

    session_id = message.get("session_id")
    if sender_type != "user" and session_id and (request_id := message.get("request_id")):
        card["source_turn"] = {"session_id": session_id, "request_id": request_id}
        blocks.append({"kind": "turn_stream", "key": "stream", **card["source_turn"],
                       "include": ["process", "plan", "changed_files"]})
    if content:
        blocks.append({"kind": "text" if sender_type == "user" else "markdown", "key": "body", "text": content})
    if images:
        blocks.append({"kind": "images", "items": images})
    if sender_type == "user":
        card.update(role="user", actions=[reply_button], timestamp=timestamp)
        if content:
            card["copy_text"] = content
        return card

    member = member or {}
    member_state = member_state or {}
    model = message.get("model")
    if not model and session_id == member.get("session_id"):
        model = member_state.get("model") or member.get("model")
    tone, role, icon = _identity(member, sender_type)
    badges = [{"label": role, "tone": tone}]
    status = message["status"]
    tool_hint = message["tool_hint"]
    waiting = status == "streaming" and member_state.get("status") == "waiting"
    queued = status == "streaming" and not waiting and (
        tool_hint == "排队中" or member_state.get("status") == "queued" or member_state.get("status_hint") == "排队中"
    )
    foldable = sender_type == "member" and not member.get("is_lead") and status == "completed" and (
        len(content) > 400 or len(content.splitlines()) > 10
    )
    metadata = [
        message.get("thinking_level") if sender_type == "member" else None,
        "排队中" if queued else None,
        "已完成" if foldable else None,
    ]
    card.update(role="assistant", surface="elevated", card_tone=tone, card_tint="avatar", sender={
        "name": sender, "avatar_tone": tone, "icon": icon, "model": model, "badges": badges,
        "subtitle": " · ".join(filter(None, metadata)) or None,
        **(_sender_avatar(member, message.get("sender_id") or sender, name=sender) if sender_type == "member"
           else {"avatar_shape": "squircle"}),
    })

    if foldable:
        card.update(appearance="compact", collapsed=not expanded)
    if foldable and not expanded:
        lines = [line.strip() for line in content.splitlines() if line.strip()]
        preview = "\n".join(_preview(line, 100) for line in lines[:3])
        if len(lines) > 3 and not preview.endswith("…"):
            preview += "…"
        card["collapsed_preview"] = preview
    if content and status == "completed":
        card["copy_text"] = content
    if status == "streaming":
        if not queued:
            badges.append({
                "label": (member_state.get("status_hint") or "待审批") if waiting else "生成中",
                "tone": "warning" if waiting else "info", "dot": True,
            })
        if queued and not content:
            blocks.append({"kind": "status", "detail": "排队中，等待当前轮次完成…"})
        elif waiting:
            blocks.append({"kind": "status", "detail": member_state.get("status_hint") or "等待确认…", "tone": "warning"})
        elif not content or (tool_hint and not queued and "source_turn" not in card):
            detail = f"› {_preview(tool_hint)}" if tool_hint and "source_turn" not in card else "正在思考…"
            blocks.append({"kind": "status", "detail": detail, "thinking": True})
        return card
    if status == "failed":
        card.pop("card_tint", None)
        card.update(appearance="danger", card_tone="danger")
        blocks.append({"kind": "status", "detail": tool_hint or "回复失败", "tone": "danger"})
    elif status == "cancelled":
        blocks.append({"kind": "status", "detail": "已停止"})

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
            icon="external-link", icon_only=False, tone="ghost", size="xs",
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


def _decision_card(decision, picked):
    decision_id = decision["decision_id"]
    payload = {"group_id": decision["group_id"], "topic_id": decision["topic_id"], "decision_id": decision_id}
    body = [_row([
        {"kind": "badge", "tone": "accent", "label": "待拍板决策"},
        _text(decision["requester_name"], "caption", "muted", truncate=True),
        _button("忽略", "dismiss_decision", icon="x", payload=payload, tone="ghost", size="xs"),
    ], justify="between", wrap=False), _text(decision["title"], "heading")]
    if decision["summary"]:
        body.append(_text(decision["summary"]))
    for option in decision["options"]:
        selected = picked == option["id"]
        labels = [_text(option["label"], "label")]
        if option["recommended"]:
            labels.append({"kind": "badge", "tone": "accent", "label": "推荐"})
        if selected:
            labels.append({"kind": "badge", "tone": "success", "label": "已预选"})
        body.append({
            "kind": "box", "gap": "xs", "action_id": "preview_decision",
            "payload": {**payload, "option_id": option["id"]},
            "node_style": {**CARD_STYLE, "padding": 10, "hover": {"bg": "$tint.soft"},
                           **({"border_color": "$accent", "bg": "$tint.selected"} if selected else {})},
            "children": [_row(labels, wrap=True), *(
                [_text(option["description"], "caption", "muted")] if option["description"] else []
            )],
        })
    body.append(_row([
        _text("可在桌面直接确认或忽略，也可在外部助手卡片中拍板。", "caption", "muted"),
        _button("确认拍板", "confirm_decision", payload=payload, disabled=picked is None, tone="primary", size="sm"),
    ], justify="between", wrap=True))
    return {
        "kind": "box", "key": f"decision-{decision_id}", "gap": "sm",
        "node_style": {**CARD_STYLE, "padding": 14, "elevation": "raised",
                       "gradient": {"from": "$tint.selected", "to": "$surface.island", "angle_deg": 120}},
        "children": body,
    }


def _build_message_list(
    messages, *, members_by_id, references, member_states, expanded_messages, today, key_prefix="",
    pinned_streaming=(), decisions=(), picks=None,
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
        summary = [
            {"kind": "icon", "name": "layers", "size": 14, "tone": "muted"},
            _text("本轮协作", "caption", "muted", shimmer=bool(counts["streaming"])),
        ]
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
        summary.append({"kind": "box", "grow": True, "children": [{"kind": "divider"}]})
        wave_progress[run_id] = _row(summary, key=f"{key_prefix}relay-wave-{run_id}", gap="xs", wrap=True)

    cards = []
    previous_date = None
    # 同毫秒的消息先于决策；较早的流式回复单列，不能参与分页边界计算。
    entries = [*messages, *decisions]
    if decisions:
        entries.sort(key=lambda item: item["created_at_ms"])
    pinned_start = len(entries)
    entries.extend(pinned_streaming)
    previous_id = None
    for index, message in enumerate(entries):
        if index == pinned_start:
            previous_id = None
            cards.append(_row([
                {"kind": "box", "grow": True, "children": [{"kind": "divider"}]},
                {"kind": "badge", "label": f"{len(pinned_streaming)} 条较早回复生成中", "tone": "info", "dot": True, "pulse": True},
                {"kind": "box", "grow": True, "children": [{"kind": "divider"}]},
            ], key="pinned-streaming-banner", align="center", gap="sm", wrap=False))
            previous_date = None
        message_date = datetime.fromtimestamp(message["created_at_ms"] / 1000).date()
        if message_date != previous_date:
            label = _format_date_label(message["created_at_ms"], today)
            cards.append(_row([
                {"kind": "badge", "label": label, "tone": "muted"},
            ], key=f"{key_prefix}{'pinned-' if index >= pinned_start else ''}date-{message_date.isoformat()}",
                justify="center"))
        previous_date = message_date
        if "decision_id" in message:
            cards.append(_decision_card(message, (picks or {}).get(message["decision_id"])))
            continue
        sender_type = message["sender_type"]
        wave = wave_progress.pop(message["relay_run_id"], None)
        if wave:
            cards.append(wave)
        sender_id = message["sender_id"] if sender_type == "member" else None
        cards.append(build_message_card(
            message,
            members_by_id.get(sender_id),
            references.get(message["reply_to_msg_id"]),
            member_states.get(execution_key(sender_id, message.get("instance_slot"))),
            expanded=message["id"] in expanded_messages,
            previous_id=previous_id,
        ))
        previous_id = message["id"]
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
            "kind": "segmented", "key": "history-mode", "action_id": "history_mode", "selected": history.mode,
            "options": [{"value": "topics", "label": "按话题"}, {"value": "search", "label": "搜消息"}],
        },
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
        heading = [_text(title, "label", truncate=True)]
        actions = []
        if history.mode == "topics":
            archived = entry["status"] == "archived"
            heading.append(_text("已归档" if archived else "进行中", "caption", "muted" if archived else "info"))
            actions.append(_button(
                "恢复并续问" if archived else "继续此话题", "history_continue",
                payload=row_payload, tone="secondary", size="xs",
            ))
        cards.append({
            "kind": "box", "key": key, "surface": "surface", "border": True, "direction": "row",
            "align": "center", "padding": "sm", "gap": "sm", "radius": "md",
            "children": [{
                "kind": "box", "gap": "xs", "grow": True, "action_id": "history_open_topic", "payload": row_payload,
                "children": [
                    _row(heading, gap="sm", wrap=False),
                    _text(preview, "caption", "muted", max_lines=2),
                    _row([_text(date_label, "caption", "muted"), {"kind": "badge", "label": detail, "tone": "muted"}]),
                ],
            }, *actions],
        })
    if not cards:
        cards.append(_text(
            "没有匹配的消息" if history.query or history.sender != "all" else "输入关键词或选择发言人",
            "caption", "muted", align="center",
        ))
    if history.mode == "topics" and len(entries) < total:
        cards.append(_row([_button(
            "加载更多话题", "history_more_topics", payload=payload, icon="chevron-down", icon_only=False, tone="ghost",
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
        _button("返回列表", "history_back", payload=payload, icon="arrow-left", icon_only=False, tone="ghost"),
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


def _meter(percent, threshold, *, compact=False):
    return {"kind": "chart", "variant": "meter", "items": [{
        "title": "" if compact else "上下文占用", "value": min(1, max(0, percent / 100)),
        "value_label": "" if compact else f"{percent:.0f}%",
        "color": "$status.warning" if percent >= threshold else "$accent",
    }]}


def _segment_hits_box(a, b, box):
    """分离轴测试：矩形的两条坐标轴和线段法线。擦边也视为相交。"""
    x, y = a
    u, v = b
    left, top, right, bottom = box
    if max(x, u) < left or min(x, u) > right or max(y, v) < top or min(y, v) > bottom:
        return False
    dx, dy = u - x, v - y
    distance = abs(dx * (top + bottom - 2 * y) - dy * (left + right - 2 * x))
    return distance <= abs(dx) * (bottom - top) + abs(dy) * (right - left)


def _canvas_route(start, end, obstacles, width, height, size, names):
    half = size / 2

    def endpoint(x, y, cx, cy):
        # 沿切线裁掉头像、选中外环及下方短名，预留箭尖间隙。
        dx, dy = cx - x, cy - y
        scale = (half + 6) / max(abs(dx), abs(dy))
        if names and dy > 0:
            below = (half + CANVAS_NAME_GAP + CANVAS_NAME_HEIGHT + 6) / dy
            beside = (CANVAS_NAME_WIDTH / 2 + 3) / abs(dx) if dx else float("inf")
            scale = max(scale, min(below, beside))
        return x + dx * scale, y + dy * scale

    x, y = start
    tx, ty = end
    dx, dy = tx - x, ty - y
    distance = hypot(dx, dy)
    best = None
    shortest = float("inf")

    def consider(points):
        nonlocal best, shortest
        # 间距较小时控制点可能已落入头像内，不能让端点回折或箭头倒指。
        for (ox, oy), (ax, ay), (bx, by) in ((start, points[0], points[1]), (end, points[-1], points[-2])):
            if (ax - ox) * (bx - ax) + (ay - oy) * (by - ay) <= 0:
                return
        segments = list(zip(points, points[1:]))
        length = sum(dist(a, b) for a, b in segments)
        if length >= shortest or any(not (3 <= u <= width - 3 and 3 <= v <= height - 3) for u, v in points):
            return
        if any(_segment_hits_box(a, b, box) for a, b in segments for box in obstacles):
            return
        best, shortest = points, length

    consider([endpoint(*start, *end), endpoint(*end, *start)])
    bend = min(.16 * distance, 42)
    for amount in (bend, -bend, 56, -56, 92, -92, 112, -112):
        cx = (x + tx) / 2 - dy / distance * amount
        cy = (y + ty) / 2 + dx / distance * amount
        ax, ay = endpoint(x, y, cx, cy)
        bx, by = endpoint(tx, ty, cx, cy)
        consider([[(1 - t)**2 * ax + 2 * t * (1 - t) * cx + t**2 * bx,
                   (1 - t)**2 * ay + 2 * t * (1 - t) * cy + t**2 * by]
                  for t in (0, .2, .4, .6, .8, 1)])

    # 沿各障碍的上下沿、左右沿与画布四边找通道，折角处用两段线柔化转向。
    for axis, extent in enumerate((width, height)):
        if start[1 - axis] == end[1 - axis]:
            continue
        lanes = {4, extent - 4}
        for box in obstacles:
            lanes.update((box[axis] - 2, box[axis + 2] + 2))
        for lane in sorted(lanes):
            if not 3 <= lane <= extent - 3:
                continue
            p, q = ((lane, y), (lane, ty)) if axis == 0 else ((x, lane), (tx, lane))
            if p == start or q == end:
                continue
            a, b = endpoint(*start, *p), endpoint(*end, *q)
            if (lane - a[axis]) * (lane - start[axis]) <= 0 or (lane - b[axis]) * (lane - end[axis]) <= 0:
                continue
            consider(_smooth_route([a, p, q, b]))

    if best is None:
        # 中心节点到续排区有时要穿过多个通道。沿障碍外角建立可见路径，
        # 用到终点的直线距离作下界，按总路程从短到长扩展。
        corners = {(u, v) for left, top, right, bottom in obstacles
                   for u in (left - 2, right + 2) for v in (top - 2, bottom + 2)
                   if 3 <= u <= width - 3 and 3 <= v <= height - 3}
        corners.add(end)
        costs = {start: 0}
        pending = [(distance, 0, [start])]
        while pending:
            _, cost, path = heappop(pending)
            point = path[-1]
            if cost > costs[point]:
                continue
            if point == end:
                path[0] = endpoint(*start, *path[1])
                path[-1] = endpoint(*end, *path[-2])
                consider(_smooth_route(path))
                consider(path)
                break
            for nxt in corners:
                if point == start and nxt == end:
                    continue
                total = cost + dist(point, nxt)
                if total >= costs.get(nxt, float("inf")):
                    continue
                if any(_segment_hits_box(point, nxt, box) for box in obstacles):
                    continue
                costs[nxt] = total
                heappush(pending, (total + dist(nxt, end), total, [*path, nxt]))
    return best


def _smooth_route(points):
    route = [points[0]]
    for a, p, b in zip(points, points[1:], points[2:]):
        x, y = p
        before, after = dist(a, p), dist(b, p)
        radius = min(8, before / 3, after / 3)
        if not radius:
            continue
        u, v = (a[0] - x) * radius / before, (a[1] - y) * radius / before
        s, t = (b[0] - x) * radius / after, (b[1] - y) * radius / after
        route.extend([[x + u, y + v], [x + (u + s) / 4, y + (v + t) / 4], [x + s, y + t]])
    return [*route, points[-1]]


def _canvas_links(positions, events, members, states, selected, width, height, size, names):
    """按成员 ID 和并发槽位归并接力。卡片收起槽位时连到所属成员。"""
    aliases = {}
    edges = {}
    for member in members:
        mid = member["id"]
        aliases[member["display_name"].casefold()] = mid
        if member["max_concurrency"] > 1:
            for slot in range(1, member["max_concurrency"] + 1):
                key = execution_key(mid, slot)
                aliases[execution_name(member, slot).casefold()] = key if key in positions else mid
                if key in positions:
                    edges[mid, key] = None
    for event in events:
        if event["sender_type"] != "member":
            continue
        mid = event["sender_id"]
        source = execution_key(mid, event["instance_slot"])
        if source not in positions:
            source = mid
        targets = {aliases.get(name.casefold()) for name in event["mentions"]}
        if "all" in event["mentions"]:
            targets.update(m["id"] for m in members)
        if reply := event["reply_member"]:
            key = execution_key(reply, event["reply_slot"])
            targets.add(key if key in positions else reply)
        for target in sorted(targets - {None, source}):
            if source in positions and target in positions:
                edges[source, target] = event["id"]

    if not events and members:
        anchor = next((m for m in members if m["is_lead"]), members[0])
        for member in members:
            if member != anchor:
                edges[anchor["id"], member["id"]] = None

    # 整个节点（含可见短名）四周各留 4px 给描边及箭头。
    rx = (max(size, CANVAS_NAME_WIDTH) if names else size) / 2 + 4
    top = size / 2 + 4
    bottom = top + (CANVAS_NAME_GAP + CANVAS_NAME_HEIGHT if names else 0)
    boxes = {key: (x - rx, y - top, x + rx, y + bottom) for key, (x, y) in positions.items()}
    related = {selected}
    layers = [[]]
    point_count = 0
    for (source, target), event_id in edges.items():
        direct = selected in (source, target)
        if direct:
            related.update((source, target))
        state = states.get(target, {})
        recent = event_id is not None and event_id == events[-1]["id"]
        color = "$border.hairline"
        if state.get("status") in ("queued", "waiting"):
            color = "$status.warning"
        elif direct or recent or state.get("status") == "running":
            color = "$accent"
        obstacles = [box for key, box in boxes.items() if key not in (source, target)]
        route = _canvas_route(positions[source], positions[target], obstacles, width, height, size, names)
        if route is None:
            continue
        # 按实际点数分层，保证折线和对应箭头同层。
        cost = len(route) + (3 if event_id is not None else 0)
        if point_count + cost > 256:
            layers.append([])
            point_count = 0
        point_count += cost
        commands = layers[-1]
        opacity = .2 if selected and not direct else 1 if direct else .8
        commands.append({"kind": "polyline", "points": route, "stroke": color,
                         "stroke_width": 2 if direct else 1.5, "opacity": opacity})
        if event_id is not None:
            tx, ty = route[-1]
            dx, dy = tx - route[-2][0], ty - route[-2][1]
            length = hypot(dx, dy)
            ux, uy = dx / length, dy / length
            commands.append({"kind": "polygon", "fill": color, "opacity": opacity, "points": [
                [tx, ty], [tx - ux * 5 - uy * 3, ty - uy * 5 + ux * 3],
                [tx - ux * 5 + uy * 3, ty - uy * 5 - ux * 3],
            ]})
    return [{"kind": "vector", "key": f"canvas-links-{i}", "width": width, "height": height,
             "commands": commands, "node_style": {"position": "absolute", "top": 0, "left": 0}}
            for i, commands in enumerate(layers)], related


def _modal_canvas_metrics(entry_count):
    if entry_count <= 3:
        return 396, 340
    if entry_count == 4:
        return 460, 360
    if entry_count == 5:
        return 520, 380
    if entry_count <= 8:
        return 600, 420
    return 720, 440


def _canvas(group, members, states, events, selected, surface, names):
    entries = []
    for member in sorted(members, key=lambda m: not m["is_lead"]):
        slots = [] if member["max_concurrency"] == 1 else [
            (member, slot) for slot in range(1, member["max_concurrency"] + 1)
            if execution_key(member["id"], slot) in states
        ]
        if entries and len(slots) > 1:
            entries.append(slots.pop(0))
        entries.append((member, None))
        entries.extend(slots)

    if surface == "modal":
        width, base_height = _modal_canvas_metrics(len(entries))
        size, capacity = 48, 12
    else:
        width, base_height, size, capacity = 360, 376, 44, 8

    # 以 Lead（无 Lead 时第一位成员）为圆心。超出一圈的并发槽位在下方续排。
    columns = width // 90
    orbit = min(capacity, len(entries) - 1)
    height = base_height + 90 * ceil((len(entries) - 1 - orbit) / columns)
    positions = {}
    for i, (member, slot) in enumerate(entries):
        if i == 0:
            x, y = width / 2, base_height * .49
        elif i <= orbit:
            angle = pi + (i - 1) * 2 * pi / orbit
            x, y = width * (.5 + .36 * cos(angle)), base_height * (.49 + .36 * sin(angle))
        else:
            row, col = divmod(i - orbit - 1, columns)
            x, y = (col + .5) * width / columns, base_height + row * 90 + 35
        positions[execution_key(member["id"], slot)] = (round(x), round(y))
    if selected not in positions:
        selected = None
    links, related = _canvas_links(positions, events, members, states, selected, width, height, size, names)
    nodes = []
    group_payload = {"group_id": group["id"], "topic_id": group["topic_id"]}
    for member, slot in entries:
        mid = member["id"]
        key = execution_key(mid, slot)
        x, y = positions[key]
        name = execution_name(member, slot)
        tint, role, _ = _identity(member)
        state = states.get(key, {})
        status = state.get("status", "idle")
        hint = state.get("status_hint") or "待命"
        percent = state.get("context_percent")
        usage = "暂无" if percent is None else f"{percent:.0f}%"
        target = {**group_payload, "member_id": mid}
        if slot:
            target["instance_slot"] = slot
            role = f"槽位 {slot}"
        tooltip = f"{name} · {role} · {hint} · 上下文 {usage}"
        style = {"position": "absolute", "left": x - size // 2, "top": y - size // 2,
                 "width": size, "height": size, "radius": 12, "overflow": "visible",
                 "flex_shrink": 0, "hover": {"opacity": 1, "elevation": "raised"}}
        children = [_portrait(member, name, size, tint)]
        if selected and key not in related:
            style["opacity"] = .24
        if key == selected:
            children.append({"kind": "box", "key": f"canvas-ring-{key}", "children": [],
                             "node_style": {"position": "absolute", "top": -5, "left": -5,
                                            "width": size + 10, "min_width": size + 10, "height": size + 10,
                                            "border_width": 2, "border_color": "$accent", "radius": 17}})
        if slot:
            children.append({"kind": "box", "key": f"slot-badge-{key}", "align": "center", "justify": "center",
                             "node_style": {"position": "absolute", "top": -5, "right": -5,
                                            "width": 17, "height": 17, "radius": 6, "bg": "$accent"},
                             "children": [_text(str(slot), "caption", "on_primary")]})
        tone = {"running": "info", "waiting": "warning", "queued": "warning", "failed": "danger"}.get(status)
        if tone:
            children.append({"kind": "box", "align": "center", "justify": "center",
                             "node_style": {"position": "absolute", "right": -3, "bottom": -3,
                                            "width": 14, "height": 14, "radius": 7, "bg": "$surface.inset"},
                             "children": [{"kind": "dot", "tone": tone, "size": 10, "pulse": status == "running"}]})
        if names:
            short = re.sub(r"执行者$", "", member["display_name"])
            short = re.sub(r"原型设计者-neon$", " Neon", short, flags=re.I)
            short = re.sub(r"原型设计者$", "设计", short).replace("方案审核者", "审核者") or member["display_name"]
            if slot:
                short = f"{_preview(short, 6 if short.isascii() else 3)}-{slot}"
            children.append({"kind": "box", "key": f"canvas-name-{key}", "align": "center", "justify": "center",
                             "node_style": {"position": "absolute", "top": size + CANVAS_NAME_GAP,
                                            "left": (size - CANVAS_NAME_WIDTH) // 2,
                                            "width": CANVAS_NAME_WIDTH, "min_width": CANVAS_NAME_WIDTH,
                                            "height": CANVAS_NAME_HEIGHT, "radius": 5, "bg": "$surface.inset"},
                             "children": [_text(short, "caption", align="center", truncate=True)]})
        nodes.append({"kind": "box", "key": f"filter-member-{key}", "action_id": "filter_member", "payload": target,
                      "tooltip": tooltip, "node_style": style, "children": children})
    # 矢量、空白点击层、成员依次叠放。复位动作不挂在任何可点击节点的祖先上。
    reset = {"kind": "box", "key": "canvas-background", "action_id": "set_view_mode",
             "payload": {**group_payload, "value": "all"}, "children": [],
             "node_style": {"position": "absolute", "left": 0, "top": 0,
                            "width": width, "height": height, "hover": {"opacity": 1}}}
    stage = {"kind": "box", "key": "collaboration-canvas", "children": [*links, reset, *nodes],
             "node_style": {"position": "relative", "width": width, "min_width": width,
                            "height": height, "flex_shrink": 0, **CARD_STYLE}}
    return {"kind": "scroll", "direction": "horizontal", "children": [stage]}


def _surface_title(icon, title, subtitle, size=26):
    return {"kind": "box", "direction": "row", "align": "center", "gap": "sm", "grow": True, "children": [
        {"kind": "box", "align": "center", "justify": "center",
         "node_style": {**CARD_STYLE, "width": size, "height": size, "radius": 10, "flex_shrink": 0},
         "children": [{"kind": "icon", "name": icon, "size": 15}]},
        {"kind": "box", "grow": True, "gap": "none", "children": [
            _text(title, "label", truncate=True), _text(subtitle, "caption", "muted", truncate=True),
        ]},
    ]}


def _panel(key, group, members, children, *, tab="canvas", body_key="canvas-body"):
    subtitle = f"{group['name']} · {len(members)} 位成员" if group else "暂未选择群聊"
    header = _row([
        _surface_title("layers", "群聊协作", subtitle),
        _button("刷新", "refresh_group", icon="rotate-cw", size="sm", tone="ghost"),
        _button("关闭右侧面板", "close_right_panel", icon="close", size="sm", tone="ghost"),
    ], gap="xs", wrap=False)
    tabs = {
        "kind": "segmented", "key": "panel-tab", "action_id": "switch_panel_tab",
        "options": [{"value": "canvas", "label": "协作拓扑画布"}, {"value": "members", "label": "成员与设置"}],
        "selected": tab, "full_width": True,
    }
    return {"kind": "column", "key": key, "grow": True, "gap": "none", "children": [
        {"kind": "box", "key": "panel-header", "gap": "sm",
         "node_style": {"padding": [10, 12, 0, 12], "flex_shrink": 0}, "children": [header, tabs]},
        {"kind": "scroll", "key": body_key, "grow": True, "children": [
            {"kind": "box", "node_style": {"padding": 12, "flex_shrink": 0}, "gap": "sm", "children": children},
        ]},
    ]}


def _model_chip(member, state, runners):
    runner = runners.get(member["runner_id"], {})
    model = member["model"] or state.get("model") or runner.get("default_model")
    thinking = member_max_thinking_level(runner, model, member["thinking_level"]) or member["thinking_level"]
    parts = [runner.get("display_name", member["runner_id"]), model or "默认模型"]
    if thinking:
        parts.append(f"最大 {thinking}")
    if member["max_concurrency"] > 1:
        parts.append(f"×{member['max_concurrency']}")
    return {
        "kind": "box", "fit_content": True,
        "node_style": {"bg": "$surface.inset", "border_color": "$border.hairline", "border_width": 1,
                       "radius": 8, "padding": [3, 7], "min_width": 0, "flex_shrink": 1},
        "children": [_text(" · ".join(parts), "mono", "muted", truncate=True)],
    }


def build_archive_page(group, topic, anchor_id, messages, earlier, later):
    """内联只读浏览。只有显式恢复才切换当前话题。"""
    target = {"group_id": group["id"], "topic_id": group["topic_id"], "target_topic_id": topic["id"]}
    heading = [_button("返回归档", "archive_back", payload=target,
                       icon="arrow-left", icon_only=False, size="xs", tone="ghost")]
    if topic["status"] == "archived":
        heading.append(_button("恢复续问", "restore_archive", payload=target, size="xs", tone="secondary"))
    page = [_row(heading, justify="between"), _text(topic["title"], "label", truncate=True)]
    if earlier:
        page.append(_button(f"更早的消息（{earlier}）", "archive_earlier", tone="ghost", size="xs",
                            payload={**target, "cursor": messages[0]["id"]}))
    for message in messages:
        match = message["id"] == anchor_id
        stamp = datetime.fromtimestamp(message["created_at_ms"] / 1000).strftime("%m-%d %H:%M")
        lines = [_row([
            _text(message["sender_name"], "label", truncate=True),
            *([{"kind": "badge", "label": "搜索命中", "tone": "accent"}] if match else []),
            _text(stamp, "caption", "muted"),
        ], justify="between")]
        lines.extend({"kind": "image", "path": image["path"], "max_height": 160, "alt": image.get("filename") or "图片"}
                     for image in message["images"])
        if text := _display_content(message):
            lines.append(_text(text, "caption", selectable=True))
        page.append({"kind": "box", "key": f"archive-read-{message['id']}", "gap": "xs",
                     "node_style": {"padding": 9, "radius": 9, "bg": "$tint.soft" if match else "$surface.inset"},
                     "children": lines})
    if not messages:
        page.append(_text("这个话题还没有消息", "caption", "muted"))
    if later:
        page.append(_button(f"更新的消息（{later}）", "archive_later", tone="ghost", size="xs",
                            payload={**target, "cursor": messages[-1]["id"]}))
    return page


def build_archive_list(group, history, archives, senders, archive_count):
    payload = {"group_id": group["id"], "topic_id": group["topic_id"]}
    query, archive_mode, archive_limit = history.query, history.mode, history.topic_limit
    search = [{"kind": "box", "grow": True, "children": [{
        "kind": "textarea", "key": "archive-search", "action_id": f"archive_search:{group['id']}",
        "value": query, "placeholder": "搜索归档话题或聊天关键词…", "rows": 1, "max_rows": 1,
        "submit_on_enter": True, "emit_on_change": True,
    }]}]
    if query:
        search.append(_button("清空搜索", "archive_clear", payload=payload, icon="close", size="xs", tone="ghost"))
    archive = [
        _row([_text("历史归档与检索", "label"), _text(f"共 {archive_count} 个归档", "caption", "muted")],
             justify="between", wrap=False),
        _row(search, gap="xs", wrap=False),
        _row([
            {"kind": "segmented", "key": "archive-mode", "action_id": "archive_mode", "selected": archive_mode,
             "options": [{"value": "topics", "label": "按话题"}, {"value": "search", "label": "搜消息"}]},
            {"kind": "select", "key": "archive-sender", "action_id": "archive_sender",
             "selected": history.sender if archive_mode == "search" else "all", "placeholder": "全部发言人",
             "options": [{"value": "all", "label": "全部发言人"}, {"value": "user", "label": "我"},
                         *({"value": f"name:{name}", "label": name} for name in senders)]},
        ], justify="between", wrap=True),
    ]
    for entry in archives[:archive_limit]:
        if archive_mode == "topics":
            key = f"archive-{entry['id']}"
            target = {**payload, "target_topic_id": entry["id"]}
            title, badge, preview = entry["title"], "已归档", entry["first_preview"]
            stamp = f"{entry['date_label']} · {entry['message_count']} 条消息"
            actions = [
                _button("浏览", "open_history", payload=target, size="xs", tone="ghost"),
                _button("恢复续问", "restore_archive", payload=target, size="xs", tone="secondary"),
            ]
        else:
            key = f"archive-message-{entry['id']}"
            target = {**payload, "target_topic_id": entry["topic_id"], "msg_id": entry["id"]}
            title, badge, preview = entry["sender_name"], _preview(entry["title"], 12), entry["preview"]
            stamp = entry["date_label"]
            actions = [_button("查看归档" if entry["topic_status"] == "archived" else "定位消息",
                               "open_history", payload=target, size="xs", tone="ghost")]
        archive.append({
            "kind": "box", "key": key, "gap": "xs",
            "node_style": {"bg": "$surface.inset", "padding": 9, "radius": 9},
            "children": [
                _row([{"kind": "box", "grow": True, "children": [_text(title, "label", truncate=True)]},
                      {"kind": "badge", "label": badge, "tone": "muted"}], wrap=False),
                _text(_preview(preview) or "暂无消息", "caption", "muted"),
                _row([_text(stamp, "caption", "muted"), _row(actions, gap="xs", wrap=False)],
                     justify="between", wrap=True),
            ],
        })
    if not archives:
        archive.append(_text("暂无匹配的归档话题" if archive_mode == "topics" else "没有匹配的历史消息",
                             "caption", "muted"))
    if len(archives) > archive_limit:
        archive.append(_button("加载更多", "more_archives", payload=payload, size="xs", tone="ghost"))
    return archive


def _roster(group, members, states, selected, threshold, page, runners):
    entries = []
    running = 0
    for member in sorted(members, key=lambda m: not m["is_lead"]):
        mid = member["id"]
        slots = [(member, i) for i in range(1, member["max_concurrency"] + 1)
                 if member["max_concurrency"] > 1 and execution_key(mid, i) in states]
        running += any(states.get(execution_key(mid, i), {}).get("status") == "running"
                       for _, i in slots or [(member, None)])
        entries.append((member, None))
        entries.extend(slots)
    online = sum(bool(runners.get(m["runner_id"], {}).get("available")) for m in members)
    header = _row([
        _surface_title("bot", "群聊成员", f"{online}/{len(members)} 在线 · {running} 运行中", 30),
        _button("关闭花名册", "close_roster", icon="close", size="xs", tone="ghost"),
    ], wrap=False)
    rows = []
    children = [header, {"kind": "box", "key": "member-roster", "gap": "none",
                         "node_style": {**CARD_STYLE, "padding": 4}, "children": rows}]
    if not entries:
        rows.append(_text("在成员与设置中添加成员" if group else "先在左侧选择一个群聊",
                          "caption", "muted", align="center"))
    pages = ceil(len(entries) / ROSTER_PAGE_SIZE)
    page = max(0, min(page, pages - 1))
    start = page * ROSTER_PAGE_SIZE
    for member, slot in entries[start:start + ROSTER_PAGE_SIZE]:
        mid = member["id"]
        key = execution_key(mid, slot)
        state = states.get(key, {})
        status = state.get("status", "idle")
        tint, role, _ = _identity(member)
        name = execution_name(member, slot)
        target = {"group_id": group["id"], "topic_id": group["topic_id"], "member_id": mid}
        if slot:
            target["instance_slot"] = slot
            role = f"槽位 {slot}"
        elif member["max_concurrency"] > 1:
            role += f" ×{member['max_concurrency']}"
        percent = state.get("context_percent")
        hint = state.get("status_hint") or "待命"
        usage = "—" if percent is None else f"{percent:.0f}%"
        tone = {"running": "info", "waiting": "warning", "queued": "warning", "failed": "danger"}.get(status, "success")
        style = {**INTERACTIVE_STYLE, "padding": [4, 8], "radius": 10, "min_height": 42}
        if selected == key:
            style.update(bg="$tint.selected", border_width=1, border_color="$accent")
        rows.append({
            "kind": "box", "key": f"filter-member-{key}", "action_id": "filter_member", "payload": target,
            "tooltip": f"{name} · {role} · {hint} · 上下文 {usage}",
            "direction": "row", "align": "center", "gap": "sm", "node_style": style,
            "children": [
                _portrait(member, name, 25, tint),
                {"kind": "box", "grow": True, "gap": "none", "children": [
                    _text(name, "label", truncate=True), _text(f"{role} · {hint}", "caption", "muted", truncate=True),
                ]},
                {"kind": "dot", "tone": tone, "size": 6, "pulse": status == "running"},
                _text(f"上下文 {usage}", "caption", "warning" if percent is not None and percent >= threshold else "muted"),
            ],
        })
    if pages > 1:
        payload = {"group_id": group["id"], "topic_id": group["topic_id"]}
        children.append(_row([
            _button("上一页", "roster_page", key="roster-prev", icon="arrow-left", size="xs",
                    tone="ghost", disabled=page == 0, payload={**payload, "page": page - 1}),
            _text(f"{page + 1}/{pages}", "caption", "muted"),
            _button("下一页", "roster_page", key="roster-next", icon="arrow-right", size="xs",
                    tone="ghost", disabled=page + 1 == pages, payload={**payload, "page": page + 1}),
        ], gap="none", justify="center", wrap=False))
    return {"kind": "column", "key": "group-view-options", "gap": "sm", "children": children}


def build_view_options(group, members, states, events, view_mode, member_filter, *, surface,
                       threshold, archive, relay_page, roster_page=0, runners=None, show_names=True,
                       executions=(), quick_draft="", quick_revision=0, quick_busy=False, follow_up_mode="steer"):
    selected = (group["lead_member_id"], None) if group and view_mode == "main" and group["lead_member_id"] else member_filter
    selected_key = execution_key(*selected) if selected else None
    if surface == "popover":
        return _roster(group, members, states, selected_key, threshold, roster_page, runners or {})
    full = surface == "modal"
    controls = []
    if not group:
        controls.append(_text("先在左侧选择一个群聊", "caption", "muted", align="center"))
        return {"kind": "column", "children": controls} if full else _panel("group-view-options", group, members, controls)
    payload = {"group_id": group["id"], "topic_id": group["topic_id"]}
    canvas_body = None
    if members:
        canvas_body = _canvas(group, members, states, events, selected_key, surface, show_names)
        controls.append(canvas_body)
    else:
        controls.append(_text("在成员与设置中添加成员", "caption", "muted"))
    reset = {**payload, "value": "all"}
    legend = _row([
        _row([{"kind": "dot", "size": 5, "tone": tone}, _text(title, "caption", "muted")],
             gap="xs", wrap=False)
        for tone, title in (("accent", "活跃交接"), ("warning", "排队中"), ("muted", "历史回执"))
    ], gap="sm", wrap=True)
    actions = [_button("隐藏短名" if show_names else "显示短名", "toggle_canvas_names",
                       payload=payload, size="xs", tone="ghost")]
    if full:
        actions.append(_button("刷新", "refresh_group", icon="rotate-cw", size="xs", tone="ghost"))
    bar = _row([legend, _row(actions, gap="xs", wrap=False)], justify="between", gap="sm", wrap=True)
    controls.append(bar)
    canvas = ([{"kind": "box", "align": "center", "children": [canvas_body]}, bar]
              if full and canvas_body else controls)
    controls = []
    if selected:
        mid, slot = selected
        member = next(m for m in members if m["id"] == mid)
        target = {**payload, "member_id": mid}
        if slot is not None:
            target["instance_slot"] = slot
        state = states.get(selected_key, {})
        name = execution_name(member, slot)
        tone, role, _ = _identity(member)
        hint = state.get("status_hint") or "待命"
        status = state.get("status")
        busy = status in {"running", "waiting", "queued"}
        status_tone = {"running": "info", "waiting": "warning", "queued": "warning", "failed": "danger"}
        open_session_id = state.get("session_id") or state.get("history_session_id")
        aggregate = slot is None and member["max_concurrency"] > 1
        can_reset = any(
            states.get(execution_key(mid, index), {}).get("session_id")
            for index in range(1, member["max_concurrency"] + 1)
        ) if aggregate else bool(state.get("session_id"))
        detail = [
            _row([
                _portrait(member, name, 28, tone),
                {"kind": "box", "grow": True, "children": [_text(name, "label", truncate=True)]},
                {"kind": "badge", "label": f"槽位 {slot}" if slot else role, "tone": tone},
                _button("返回摘要", "set_view_mode", payload=reset, icon="close", icon_only=False,
                        size="xs", tone="ghost"),
            ], gap="xs", wrap=False),
            _row([_model_chip(member, state, runners or {}),
                  {"kind": "badge", "label": hint, "tone": status_tone.get(status, "muted")}], gap="xs", wrap=True),
        ]
        if (percent := state.get("context_percent")) is not None:
            detail.append(_meter(percent, threshold))
        else:
            detail.append(_text("等待上报上下文水位" if busy else "当前无活跃会话上下文", "caption", "muted"))
        actions = [
            _button("@提及", "mention_member", payload=target, size="xs", tone="secondary", full_width=True),
            _button("查看原会话", "open_session", payload={"session_id": open_session_id}, disabled=not open_session_id,
                    icon="external-link", icon_only=False, tone="secondary", size="xs", full_width=True),
            _button("停止" if busy else "重置上下文", "stop_member" if busy else "reset_member",
                    tooltip=("停止该成员全部槽位" if busy else "重置该成员全部槽位的上下文") if aggregate
                    else ("停止" if busy else "重置上下文"),
                    payload=target, icon="square" if busy else "rotate-cw", icon_only=False, full_width=True,
                    tone="danger" if busy else "ghost", size="xs", disabled=hint == "停止中" if busy else not can_reset),
        ]
        detail.append({"kind": "grid", "columns": 2, "gap": "xs", "children": actions})
        controls.append({"kind": "box", "key": "canvas-detail", "node_style": {**CARD_STYLE, "padding": 10},
                         "gap": "sm", "children": detail})
    if full:
        timeline = [_text("本话题接力时间线", "label")]
        relay_page = min(relay_page, max(0, (len(events) - 1) // 50))
        start = relay_page * 50
        visible = events[start:start + 50]
        if len(events) > 50:
            timeline.append(_row([
                _button("上一页", "relay_page", payload={**payload, "page": relay_page - 1},
                        disabled=not start, tone="ghost", size="xs"),
                _text(f"{relay_page + 1} / {(len(events) + 49) // 50}", "caption", "muted"),
                _button("下一页", "relay_page", payload={**payload, "page": relay_page + 1},
                        disabled=start + 50 >= len(events), tone="ghost", size="xs"),
            ], justify="between"))
    else:
        run = events[-1]["relay_run_id"] if events else None
        recent = [e for e in events if e["relay_run_id"] == run] if run else events[-4:]
        replies = [e for e in recent if e["sender_type"] == "member"]
        timeline = [_row([_text("本轮接力摘要", "label"),
                          {"kind": "badge", "label": f"{len(replies)} 条协作回复", "tone": "info"}],
                         justify="between", wrap=False)]
        visible = recent[-4:]
    if not visible:
        timeline.append(_text("点击画布成员，提及并发起协作", "caption", "muted"))
    for event in visible:
        stamp = datetime.fromtimestamp(event["created_at_ms"] / 1000).strftime("%H:%M")
        recipients = "、".join(event["mentions"])
        title = event["sender_name"] + (f" · 交给 {recipients}" if recipients else "")
        timeline.append({
            "kind": "box", "key": f"relay-{event['id']}", "action_id": "open_history",
            "payload": {**payload, "msg_id": event["id"]}, "gap": "xs",
            "node_style": {"padding": 7, "radius": 8, "hover": {"bg": "$tint.soft"}},
            "children": [
                _row([_text(stamp, "caption", "muted"), _text(_preview(title), "label", truncate=True)], wrap=False),
                _text(_preview(event["preview"]) or "…", "caption", "muted", truncate=True),
            ],
        })
    sections = [{"kind": "box", "gap": "xs", "node_style": {**CARD_STYLE, "padding": 10}, "children": children}
                for children in (timeline, archive)]
    controls.extend(sections)
    if not full:
        return _panel("group-view-options", group, members, [*canvas, *controls])
    composer = {
        "kind": "chat_composer", "surface": "tinted", "key": QUICK_KEY, "input_key": QUICK_KEY, "value": quick_draft,
        "action_id": f"canvas_send:{group['id']}:{group['topic_id']}",
        "placeholder": "输入 @成员，发送至当前群聊话题…", "rows": 1, "max_rows": 3,
        "submit_on_enter": True, "emit_on_change": True, "revision": quick_revision, "allow_images": False,
        "leading_actions": [], "trailing_actions": [build_composer_send_actions(group, quick_busy, follow_up_mode, quick=True)],
    }
    if members:
        composer["completions"] = _mentions(group, members, executions, states)
    return {"kind": "column", "key": "canvas-full", "grow": True, "gap": "sm", "children": [
        {"kind": "box", "direction": "row", "align": "stretch", "grow": True, "gap": "md",
         "node_style": {"min_height": 0}, "children": [
             {"kind": "box", "grow": True, "node_style": {"min_width": 0, "min_height": 0}, "children": [
                 {"kind": "scroll", "key": "canvas-stage", "grow": True,
                  "children": [{"kind": "column", "gap": "sm", "node_style": {"flex_shrink": 0},
                                "children": canvas}]},
             ]},
             {"kind": "box", "node_style": {"width": 284, "flex_shrink": 0, "min_height": 0}, "children": [
                 {"kind": "scroll", "key": "canvas-inspector", "grow": True, "children": controls},
             ]},
         ]},
        composer,
    ]}


def _mentions(group, members, executions, member_states):
    items = []
    for member in members:
        model = member_states.get(member["id"], {}).get("model") or member.get("model")
        item = {"value": member["display_name"], "label": member["display_name"], "tone": _identity(member)[0]}
        item.update(_sender_avatar(member, member["id"]))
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
                items.append({"value": name, "label": name, "tone": _identity(instance)[0],
                              "detail": state.get("status_hint") or "已有会话", **_sender_avatar(member, member["id"])})
    items.append({"value": "all", "label": "全体成员", "detail": f"依次通知 {len(members)} 位成员",
                  **_sender_avatar(group, group["id"], scope="group")})
    return [{"trigger": "@", "title": "提及群成员", "items": items}]


def build_composer_send_actions(group, recipient_busy, follow_up_mode, *, quick=False):
    action, key, prefix = ("canvas_send", QUICK_KEY, "canvas") if quick else ("send", COMPOSER_KEY, "composer")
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
                label, action, key=f"{prefix}-send" if primary else f"{prefix}-send-alternate",
                icon=icon, icon_only=False, tooltip=tooltip, payload={**send_payload, "delivery_mode": mode},
                tone="primary" if primary else "secondary", size="sm", include_input_keys=[key],
            ))
    else:
        send_buttons.append(_button(
            "发送", action, key=f"{prefix}-send", icon="arrow-up", icon_only=False, payload=send_payload,
            tone="primary", size="sm", include_input_keys=[key],
        ))
    return _row(send_buttons, key=f"{prefix}-actions", gap="xs", wrap=False)


def build_main_header(group, *, topics=(), topic_states=None, empty_topic_ids=()):
    root = {
        "kind": "box", "key": "group-header", "direction": "row", "align": "center",
        "justify": "between", "padding_x": "md", "padding_y": "none", "gap": "sm", "wrap": False,
    }
    if group is None:
        return {**root, "children": [_text("智能体群聊", "title")]}
    group_payload = {"group_id": group["id"], "topic_id": group["topic_id"]}
    topic_states = topic_states or {}
    items = []
    for topic in topics:
        topic_id = topic["id"]
        empty = topic_id in empty_topic_ids
        tone = topic_states.get(topic_id)
        status = {"warning": "待审批或待回答", "info": "运行中"}.get(tone)
        selected = topic_id == group["topic_id"]
        unread = 0 if selected else topic["unread_count"]
        tooltip = " · ".join(filter(None, (
            topic["title"], status, f"{unread} 条未读" if unread else None,
            "双击重命名" if selected else None,
        )))
        item = {
            "id": topic_id, "label": topic["title"], "tooltip": tooltip,
            "closable": len(topics) > 1 or not empty, "close_icon": "close",
            "close_tooltip": "关闭话题" if empty else "归档话题",
            "payload": {"group_id": group["id"], "topic_id": topic_id},
        }
        if tone:
            item.update(dot_tone=tone, dot_pulse=tone == "info")
        if unread:
            item.update(badge=str(unread), badge_tone="danger")
        items.append(item)
    tabs = {
        "kind": "tab_strip", "key": "topic-tabs", "grow": True, "items": items,
        "active_id": group["topic_id"], "select_action_id": "select_topic",
        "close_action_id": "archive_topic", "rename_action_id": "rename_topic",
        "reorder_action_id": "reorder_topics", "add_action_id": "new_topic", "add_tooltip": "新建并行话题", "add_payload": group_payload,
    }
    return {**root, "children": [tabs]}


def build_header_tools(group, members, *, active, view_active, view_mode, member_filter):
    current_filter = "主线" if view_mode == "main" else None
    if member_filter is not None:
        member_id, slot = member_filter
        member = next(member for member in members if member["id"] == member_id)
        current_filter = execution_name(member, slot)
    view_button = _button(
        "协作画布", "view_options", icon="layers", size="md", popover_trigger=True, right_panel_trigger=True,
        tone="secondary" if view_active or current_filter else "ghost",
        tooltip=f"协作画布（当前筛选：{current_filter}）" if current_filter else "协作画布",
    )
    if group is None:
        return _row([view_button, {"kind": "context_actions"}], gap="xs", wrap=False)

    overview = []
    if members:
        overview.append(_row([
            _portrait(member, member["display_name"], 18, _identity(member)[0], overlap=index > 0)
            for index, member in enumerate(members[:3])
        ], gap="none", wrap=False))
    overview.append(_text(f"{len(members)} 成员", "caption", "muted", truncate=True))
    if active:
        overview.append({"kind": "dot", "tone": "info", "size": 6, "pulse": True})
    member_overview = {
        "kind": "box", "key": "member-overview", "direction": "row",
        "align": "center", "gap": "xs", "surface": "inset", "radius": "full", "padding_x": "sm", "padding_y": "xs",
        "node_style": {"bg": "$tint.soft", "inner_highlight": True},
        "children": overview,
    }
    tools = _row([view_button, {"kind": "context_actions"}], gap="xs", wrap=False)
    return _row([tools, member_overview], key="group-tools", gap="sm", wrap=False)


def build_main_view(
    group, members=(), messages=(), *, member_states=None,
    controls=(), composer_revision=0, composer_initial_value="", reply_to=None,
    referenced_messages=None, expanded_messages=(), earlier_count=0, has_later=False, active_control_index=0,
    executions=None, earlier_message=None, reading_revision=0,
    member_filter=None, mainline=False, decisions=(), picks=None, hidden_replies=0, pinned_streaming=(), queue_items=(),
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
                    _button("新建群聊", "new_group", icon="plus", icon_only=False, tone="primary"),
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
    visible_decisions = []
    for decision in decisions:
        created = decision["created_at_ms"]
        if earlier_count and (not messages or created < messages[0]["created_at_ms"]):
            continue
        if has_later and (not messages or created > messages[-1]["created_at_ms"]):
            continue
        if member_filter:
            member_id, slot = member_filter
            if decision["requester_id"] != member_id:
                continue
            if slot is not None and decision["requester_name"] != execution_name(members_by_id[member_id], slot):
                continue
        elif mainline and decision["requester_id"] != group["lead_member_id"]:
            continue
        visible_decisions.append(decision)
    message_cards = _build_message_list(
        messages,
        members_by_id=members_by_id, references=references,
        member_states=member_states, expanded_messages=expanded_messages, today=today,
        pinned_streaming=pinned_streaming, decisions=visible_decisions, picks=picks,
    )
    if hidden_replies:
        timeline_footer.append(_row([
            _button(
                f"已折叠 {hidden_replies} 条协作回执", "set_view_mode", key="show-collaborative-replies",
                payload={**group_payload, "value": "all"}, icon="chevron-down", icon_only=False, tone="ghost", size="xs",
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
        if member_filter:
            member_id, slot = member_filter
            name = execution_name(members_by_id[member_id], slot)
            empty = [_text(f"{name} 暂无本话题消息", "title", align="center")]
        elif members:
            empty = [
                _portrait(group, group["name"], 64, "accent", scope="group"),
                _text(group["name"], "title", align="center"),
            ]
            if group.get("description"):
                empty.append(_text(group["description"], "caption", "muted", align="center"))
            chips = []
            for member in members:
                name = member["display_name"]
                tone, role, _ = _identity(member)
                maximum = member.get("max_concurrency", 1)
                detail = "Lead" if member.get("is_lead") else f"最多 {maximum} 任务" if maximum > 1 else role
                chips.append({
                    "kind": "box", "key": f"mention-{member['id']}", "action_id": "mention_member",
                    "payload": {**group_payload, "member_id": member["id"]}, "tooltip": f"提及 @{name}",
                    "direction": "row", "align": "center", "gap": "xs", "radius": "full",
                    "fit_content": True, "padding_x": "sm", "padding_y": "xs", "border": False,
                    "node_style": {"bg": "$tint.soft", "hover": {"bg": "$tint.selected"}},
                    "children": [
                        _portrait(member, name, 20, tone),
                        _text(f"@{name}", "label", tone), _text(f"· {detail}", "caption", "muted"),
                    ],
                })
            empty.extend([
                _row(chips, key="mention-members", justify="center", wrap=True),
                _text("输入需求，或点击上方成员开始协作", "caption", "muted", align="center"),
            ])
        else:
            empty = [
                _portrait(group, group["name"], 64, "accent", scope="group"),
                _text("还没有消息", "title", align="center"),
                _text("在右侧面板添加成员后，即可发起协作。", "caption", "muted", align="center"),
            ]
        timeline["empty_state"] = {
            "kind": "column", "key": "chat-empty", "align": "center", "gap": "md", "children": empty,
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
            "accent": message["sender_type"] == "bot" or bool(member.get("is_lead")),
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
        "kind": "chat_composer", "surface": "tinted", "key": COMPOSER_KEY, "input_key": COMPOSER_KEY, "value": composer_initial_value,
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
        composer["completions"] = _mentions(group, members, executions, member_states)

    children = []
    if mainline or member_filter:
        label = "主线视角" if mainline else execution_name(members_by_id[member_filter[0]], member_filter[1])
        children.append(_row([
            _text(label, "caption", "accent", truncate=True),
            _button("恢复全部", "set_view_mode", payload={**group_payload, "value": "all"},
                    tone="ghost", size="xs", icon="rotate-cw", icon_only=False),
        ], key="filter-banner", justify="between", wrap=False,
            node_style={**CARD_STYLE, "bg": "$tint.soft", "margin": [4, 10], "padding": [3, 10]}))
    return {**root, "children": [*children, timeline, composer]}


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
    form_header = _row([
        _button("返回", cancel_action, payload=payload, icon="arrow-left", tone="ghost", size="xs"),
        _text(heading, "title"),
    ], wrap=False)
    fields = []
    if not template and not form_id:
        manage = _button("管理模版", "open_member_templates", tone="ghost", size="xs")
        fields.append({
            "kind": "column", "key": "member-template-picker", "gap": "xs", "children": [
                _row([_text("从模版选择", "label"), manage], justify="between") if templates else manage,
                _row([
                    {"kind": "box", "key": f"apply-template-{item['id']}", "action_id": "apply_member_template",
                     "payload": {**payload, "template_id": item["id"]}, "direction": "row", "align": "center",
                     "gap": "xs", "padding": "xs", "radius": "md", "fit_content": True,
                     "node_style": {"bg": "$tint.soft", "hover": {"bg": "$tint.selected"}},
                     "children": [_portrait(item, item["name"], 18, "accent", scope="template"),
                                  _text(item["name"], "caption", truncate=True)]}
                    for item in templates
                ], gap="xs"),
            ],
        })
    fields.append(_avatar_editor(form, revision))
    # 离开分页会卸载控件，随编辑回传草稿；切换对象时用 revision 重置。
    fields.append(_field(name_label, {
        "kind": "textarea", "key": "mf_display_name", "label": name_label,
        "rows": 1, "max_rows": 1, "emit_on_change": True, "submit_on_enter": True, "revision": revision,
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
    role_fields = [
        _text("角色与权限", "label"),
        {"kind": "textarea", "key": "mf_role_prompt", "action_id": f"mf_role_prompt_{revision}",
         "label": "角色说明", "value": form.get("role_prompt", ""), "rows": 3, "max_rows": 5,
         "emit_on_change": True, "revision": revision},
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
    ]
    if form.get("max_concurrency", 1) > 1:
        role_fields.append(
            _field("最大同时任务数", {
                "kind": "segmented", "key": "mf_max_concurrency", "action_id": "mf_max_concurrency",
                "options": [{"value": str(limit), "label": str(limit)} for limit in range(2, 6)],
                "selected": str(form["max_concurrency"]), "full_width": True,
            }),
        )
    sections = [{"kind": "box", "gap": "sm", "padding": "sm", "node_style": CARD_STYLE, "children": section}
                for section in (fields, role_fields)]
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
    if not template and same_config and form["avatar"] != saved["avatar"]:
        # 老成员可能未指定最大思考档位，纯展示变更不要求补齐执行配置。
        can_save = True
    footer = _row([
        *actions,
        _button("取消", cancel_action, payload=payload, tone="ghost"),
        _button("保存", save_action, payload=payload, icon="check", icon_only=False, tone="primary",
                include_input_keys=["mf_display_name", "mf_role_prompt"],
                disabled=bool(form.get("saving")) or not can_save),
    ], justify="end", wrap=False)
    return {"kind": "column", "key": "panel-template-form" if template else "panel-member-form",
            "gap": "sm", "children": [form_header, *sections, footer]}


def _build_group_settings(group, workspaces, draft, revision, archive_count):
    payload = {"group_id": group["id"], "topic_id": group["topic_id"]}
    workspace_id = group["workspace_id"]
    workspace_options = _workspace_options(workspaces)
    if workspace_id not in workspaces:
        workspace_options.insert(0, {"value": workspace_id, "label": "当前工作区已移除"})
    basic = [
        _text("基本信息与工作区", "label"),
        _avatar_editor(draft, revision),
        _field("群名", {"kind": "textarea", "key": "gs_name", "label": "群名", "rows": 1, "max_rows": 1,
                        "emit_on_change": True, "submit_on_enter": True, "revision": revision,
                        "value": draft.get("name", group["name"]),
                        "action_id": f"gs_name_{revision}"}),
        _field("绑定工作区", {
            "kind": "select", "key": "gs_workspace", "action_id": "gs_workspace",
            "selected": draft.get("workspace_id", workspace_id),
            "options": workspace_options, "placeholder": "请选择工作区",
        }),
    ]
    if group["summary"]:
        basic.append({
            "kind": "box", "surface": "inset", "padding": "sm", "radius": "md", "gap": "xs",
            "children": [
                _row([_text("当前话题摘要", "label"),
                      _button("清空摘要", "clear_summary", payload=payload, icon="trash-2", tone="ghost", size="xs")],
                     justify="between", wrap=False),
                {"kind": "markdown", "key": "group-summary", "content": group["summary"]},
            ],
        })
    numbers = [("context_warn_percent", "上下文预警阈值 (%)"),
               ("watchdog_idle_seconds", "模型超时 (秒)"), ("watchdog_tool_seconds", "工具超时 (秒)")]
    fields = [
        _field(label, {"kind": "textarea", "key": f"gs_{key}",
                       "rows": 1, "max_rows": 1, "emit_on_change": True, "submit_on_enter": True, "revision": revision,
                       "value": draft.get("numbers", {}).get(key, str(int(draft[key]))),
                       "action_id": f"gs_{key}_{revision}"})
        for key, label in numbers
    ]
    rules = [
        _text("协作规则与提醒", "label"),
        _field("默认追问方式（成员忙碌时）", {
            "kind": "segmented", "key": "gs_follow_up_mode", "action_id": "gs_follow_up_mode",
            "full_width": True, "selected": draft["follow_up_mode"],
            "options": [{"value": "steer", "label": "实时插话"}, {"value": "queue", "label": "排队等待"}],
        }),
        fields[0],
        {"kind": "grid", "columns": 2, "gap": "sm", "children": fields[1:]},
        _button("更多提醒设置", "notification_settings", payload=payload, icon="settings", icon_only=False,
                size="sm", tone="ghost"),
        _button("保存群聊设置", "save_group_settings", payload=payload, icon="check", icon_only=False,
                tone="primary", full_width=True, include_input_keys=["gs_name", *(f"gs_{key}" for key, _ in numbers)]),
    ]
    archive = [
        _text("历史与归档", "label"),
        {"kind": "box", "direction": "row", "align": "center", "surface": "inset",
         "border": True, "padding": "sm", "radius": "md", "gap": "xs",
         "action_id": "open_history", "payload": payload, "children": [
             {"kind": "icon", "name": "messages-square", "tone": "accent", "size": 16},
             {"kind": "box", "grow": True, "children": [_text("历史话题与记录", "label", truncate=True)]},
             _text(f"共 {archive_count} 个归档", "caption", "muted"),
             {"kind": "icon", "name": "chevron-right", "tone": "muted", "size": 14},
         ]},
        _button("归档此群聊", "archive_group", payload=payload, icon="archive", icon_only=False,
                full_width=True, tone="ghost", size="sm", node_style={
                    "bg": {"light": "#DC262610", "dark": "#F871711C"}, "text_color": "$status.error",
                    "radius": 8, "hover": {"bg": {"light": "#DC26261F", "dark": "#F871712B"}},
                }),
    ]
    return {"kind": "column", "key": "panel-group-settings", "gap": "sm", "children": [
        {"kind": "box", "gap": "sm", "node_style": {**CARD_STYLE, "padding": 12}, "children": section}
        for section in (basic, rules, archive)
    ]}


def build_right_panel(
    group, members=(), *, workspaces=None, runners=None, member_states=None, tab="members",
    member_form=None, group_settings=None, revision=0, context_warn_percent=70, templates=(), archive_count=0,
):
    children = []
    runners = runners or {}
    panel = _panel("right-panel-root", group, members, children, tab="members",
                   body_key="panel-form" if member_form and tab == "members" else f"panel-{tab}")
    if group is None:
        children.append(_text("先在左侧选择一个群聊", "caption", "muted", align="center"))
        return panel
    payload = {"group_id": group["id"], "topic_id": group["topic_id"]}
    if tab == "settings":
        children.append(_row([
            _button("返回成员", "switch_panel_tab", icon="arrow-left", icon_only=False, size="xs",
                    tone="ghost", payload={**payload, "value": "members"}),
            _text("群聊设置与提醒", "label"),
        ], wrap=False))
        children.append(_build_group_settings(group, workspaces or {}, group_settings, revision, archive_count))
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

    children.append(_row([
        _button("添加成员", "add_member", payload=payload, icon="plus", icon_only=False, tone="primary", size="sm"),
        _button("成员模版", "open_member_templates", payload=payload, tone="secondary", size="sm"),
        _button("群设置", "open_group_settings", payload={**payload, "value": "settings"}, tone="secondary", size="sm"),
    ], gap="xs", wrap=True))
    for member in members:
        member_id = member["id"]
        state = member_states.get(member_id, {})
        name = member["display_name"]
        maximum = member["max_concurrency"]
        payload = {"group_id": group["id"], "topic_id": group["topic_id"], "member_id": member_id}
        tone, role, _ = _identity(member)
        bottom = []
        busy = False
        for slot in range(1, maximum + 1) if maximum > 1 else [None]:
            key = execution_key(member_id, slot)
            usage = member_states.get(key, {})
            status = usage.get("status", "idle")
            hint = usage.get("status_hint") or "待命"
            running = status in {"running", "waiting", "queued"}
            session_id = usage.get("session_id")
            percent = usage.get("context_percent")
            if not running and not session_id and percent is None:
                continue
            busy |= running
            status_tone = {"waiting": "warning", "queued": "warning", "running": "info"}.get(status, "muted")
            row = [{"kind": "dot", "tone": status_tone, "size": 5, "pulse": status == "running"}]
            if slot is not None:
                row.append(_text(f"槽位 {slot}", "caption"))
            row.append({"kind": "box", "grow": True, "children": [
                _text(hint, "caption", status_tone, truncate=True),
            ]})
            if percent is not None:
                row.append(_text(f"{percent:.0f}%", "caption", "warning" if percent >= context_warn_percent else "muted"))
            if session_id:
                row.append(_button("查看原会话", "open_session", payload={"session_id": session_id},
                                   icon="external-link", tone="ghost", size="xs"))
            if running or session_id:
                target = {**payload, "instance_slot": slot} if slot else payload
                row.append(_button(
                    "停止" if running else "重置", "stop_member" if running else "reset_member",
                    payload=target, tone="ghost", size="xs", icon="square" if running else "rotate-cw",
                    disabled=hint == "停止中", **({"node_style": {"text_color": "$status.error"}} if running else {}),
                ))
            bottom.append({
                "kind": "column", "key": f"panel-instance-{key}", "gap": "none",
                "children": [_row(row, gap="xs", wrap=False),
                             *([_meter(percent, context_warn_percent, compact=True)] if percent is not None else [])],
            })
        if not bottom:
            bottom.append(_row([
                _row([{"kind": "dot", "tone": "muted", "size": 5}, _text("待命", "caption", "muted")], gap="xs"),
                _text(f"并发上限 ×{maximum}" if maximum > 1 else "单会话", "caption", "muted"),
            ], justify="between", wrap=False))

        heading = [
            _portrait(member, name, 28, tone),
            {"kind": "box", "grow": True, "children": [_text(name, "label", truncate=True)]},
            {"kind": "badge", "label": role, "tone": tone},
            _button("@", "mention_member", payload=payload, tooltip=f"提及 @{name}", tone="ghost", size="xs"),
            _button("成员操作", icon="ellipsis", tone="ghost", size="xs", key=f"member-menu-{member_id}",
                    menu_items=[
                        {"label": "编辑", "action_id": "edit_member", "payload": payload, "icon": "pencil"},
                        {"label": "存为模版", "action_id": "save_member_as_template", "payload": payload, "icon": "copy"},
                        {"label": "移除", "action_id": "remove_member", "payload": payload,
                         "icon": "trash-2", "tone": "danger", "disabled": busy},
                    ]),
        ]

        runner = runners.get(member["runner_id"], {})
        metadata = [_model_chip(member, state, runners)]
        if member["permission_mode"] in ("full_access", "read_only"):
            label, permission_tone = PERMISSION_PRESENTATION[member["permission_mode"]]
            metadata.append({"kind": "badge", "label": label, "tone": permission_tone})
        tier = _service_tier_label(runner, member["model"], member["service_tier"])
        if member["service_tier"] == "fast" or tier == "Fast":
            metadata.append({"kind": "badge", "label": "Fast", "tone": "info"})
        children.append({
            "kind": "box", "key": f"panel-member-{member_id}", "surface": "surface", "border": True,
            "node_style": CARD_STYLE, "radius": "md", "padding": "sm", "gap": "sm",
            "children": [
                _row(heading, gap="xs", wrap=False),
                _row(metadata, gap="xs", wrap=True),
                {"kind": "box", "gap": "sm", "surface": "inset", "radius": "md", "padding": "sm",
                 "children": bottom},
            ],
        })
    if members:
        children.append(_row([
            {"kind": "icon", "name": "circle-alert", "tone": "warning", "size": 13},
            _text(f"上下文水位达到 {context_warn_percent:g}% 时自动高亮预警", "caption", "muted"),
        ], gap="xs"))
    return panel


def build_templates_modal(templates, runners, form, revision):
    if form is not None:
        saved = next((item for item in templates if item["id"] == form.get("id")), None)
        return _build_member_form(None, form, runners, revision, saved, template=True)
    children = [_row([_button("新建模版", "add_member_template", tone="secondary", size="xs")], justify="end")]
    if not templates:
        children.append(_text("还没有成员模版", "caption", "muted", align="center"))
    cards = []
    if templates:
        children.append({"kind": "grid", "columns": 2, "gap": "sm", "children": cards})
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
        cards.append({
            "kind": "box", "node_style": CARD_STYLE, "key": f"panel-template-{template_id}", "surface": "surface", "border": True,
            "radius": "lg", "padding": "sm", "gap": "xs", "children": [
                _row([_portrait(template, template["name"], 28, "accent", scope="template"),
                      _text(template["name"], "label", truncate=True)], wrap=False),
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
