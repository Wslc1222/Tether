"""群聊的 GPUI 声明式界面，由 Tether 宿主渲染。"""

from collections import Counter
from datetime import datetime

from store import execution_key, execution_name, same_member_selection
from zlib import crc32


COMPOSER_KEY = "composer_input"
CARD_STYLE = {
    "bg": "$surface.elevated", "border_color": "$border.highlight", "border_width": 1,
    "radius": 12, "inner_highlight": True, "elevation": "card",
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
    if "验收" in name:
        return "success", "验收", "circle-check"
    if "测试" in name or "tester" in name:
        return "success", "测试", "circle-check"
    if any(role in name for role in ("审查", "审核", "评审", "review")):
        return "success", "审查", "scan-search"
    if any(role in name for role in ("执行", "开发", "实现", "executor", "developer")):
        return "info", "执行", "square-terminal"
    if any(role in name for role in ("规划", "策划", "planner")):
        return "accent", "规划", "layers"
    return "muted", "成员", "message-square-code"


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
                "kind": "box", "key": f"group-{group_id}", "padding": "xs", "gap": "xs",
                "node_style": {**INTERACTIVE_STYLE, "radius": 10, "padding": [6, 7],
                               **({**CARD_STYLE, "bg": "$tint.selected"} if selected else {})},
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
                    _button(f"成员模版 ({template_count})", "open_member_templates",
                            icon="layers", icon_only=False, tone="ghost", size="xs"),
                ], justify="between", wrap=False),
                _button("新建群聊", "new_group", icon="plus", icon_only=False,
                        full_width=True, tone="secondary", size="sm"),
            ]},
            *sections,
        ],
    }


def build_message_card(message, member=None, reply_to=None, member_state=None, *, expanded=False, previous_id=None):
    message_id = message["id"]
    sender_type = message["sender_type"]
    card = {"kind": "chat_message", "key": f"msg-{message_id}", "actions_visibility": "hover"}
    if sender_type == "system":
        card.update(role="system", content=_display_content(message))
        if message["sender_name"] == "群聊看门狗":
            card.update(appearance="warning", sender={"name": "群聊看门狗", "icon": "circle-alert"})
        return card

    group_payload = {"group_id": message["group_id"]}
    content = message["content"]
    sender = message["sender_name"] or ("Bot" if sender_type == "bot" else "成员")
    card["content_format"] = "plain" if sender_type == "user" else "markdown"
    card["images"] = [
        {"path": image["path"], "media_type": image["media_type"], "alt": image.get("filename") or "图片"}
        for image in message.get("images", ())
    ]
    timestamp = datetime.fromtimestamp(message["created_at_ms"] / 1000).strftime("%H:%M")
    reply_button = _button(
        "回复", "reply", payload={**group_payload, "msg_id": message_id}, icon="reply", icon_only=False,
        tone="ghost", size="xs",
    )
    quoted_id = message["reply_to_msg_id"]
    directions = []
    prefix = f"{sender} " if sender_type == "user" else ""
    if mentions := message["mentions"]:
        targets = "全体成员" if "all" in mentions else _preview(
            "、".join(mentions[:3]) + ("…" if len(mentions) > 3 else ""), 66,
        )
        route = "@交接 " if sender_type == "member" else prefix
        directions.append(f"{route}→ {targets}")
    if quoted_id:
        origin = reply_to["sender_name"] if reply_to else f"消息 #{quoted_id}"
        directions.append(f"{prefix}↩ {origin}")
        if quoted_id != previous_id:
            quote = _message_preview(reply_to) if reply_to else origin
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
    tone, role, icon = _identity(member, sender_type)
    badges = [{"label": role, "tone": tone}]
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
    card.update(role="assistant", card_tone=tone, sender={
        "name": sender, "avatar_tone": tone, "icon": icon, "model": model, "badges": badges,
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
        card.update(appearance="danger", card_tone="danger", status_detail=tool_hint or "回复失败", status_tone="danger")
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
    for index, message in enumerate(all_messages):
        if index == len(messages):
            cards.append(_row([
                {"kind": "box", "grow": True, "children": [{"kind": "divider"}]},
                {"kind": "badge", "label": f"{len(pinned_streaming)} 条较早回复生成中", "tone": "info", "dot": True, "pulse": True},
                {"kind": "box", "grow": True, "children": [{"kind": "divider"}]},
            ], key="pinned-streaming-banner", align="center", gap="sm", wrap=False))
            previous_date = None
        sender_type = message["sender_type"]
        wave = wave_progress.pop(message["relay_run_id"], None)
        message_date = datetime.fromtimestamp(message["created_at_ms"] / 1000).date()
        if message_date != previous_date:
            label = _format_date_label(message["created_at_ms"], today)
            cards.append(_row([
                {"kind": "badge", "label": label, "tone": "muted"},
            ], key=f"{key_prefix}{'pinned-' if index >= len(messages) else ''}date-{message_date.isoformat()}",
                justify="center"))
        if wave:
            cards.append(wave)
        sender_id = message["sender_id"] if sender_type == "member" else None
        cards.append(build_message_card(
            message,
            members_by_id.get(sender_id),
            references.get(message["reply_to_msg_id"]),
            member_states.get(execution_key(sender_id, message.get("instance_slot"))),
            expanded=message["id"] in expanded_messages,
            previous_id=all_messages[index - 1]["id"] if index and index != len(messages) else None,
        ))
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


def build_view_options(group, members, member_states, queued_keys, latest, view_mode, member_filter, *, compact):
    heading = [_text("视图筛选", "label")]
    controls = [_row(heading, justify="between", wrap=False)]
    root = {"kind": "box", "key": "group-view-options", "gap": "sm", "children": controls,
            **({"min_height": 168} if compact else {"grow": True, "node_style": {**CARD_STYLE, "padding": 12}})}
    if not group:
        controls.append(_text("先在左侧选择一个群聊", "caption", "muted", align="center"))
        return root
    group_payload = {"group_id": group["id"], "topic_id": group["topic_id"]}
    controls.append({
        "kind": "segmented", "key": "view-mode", "action_id": "set_view_mode", "full_width": True,
        "options": [{"value": "all", "label": "全部"}, {"value": "main", "label": "主线"}],
        "selected": None if member_filter else view_mode,
    })
    if view_mode != "all" or member_filter is not None:
        heading.append(_button(
            "恢复全部", "set_view_mode", key="restore-all", payload={**group_payload, "value": "all"},
            icon="rotate-cw", icon_only=False, size="xs", tone="ghost",
        ))
    rows = []
    tones = {"running": "info", "waiting": "warning", "failed": "danger", "queued": "warning"}
    for member in members:
        member_id = member["id"]
        maximum = member["max_concurrency"]
        slots = range(1, maximum + 1) if maximum > 1 else ()
        for slot in (None, *slots):
            key = execution_key(member_id, slot)
            state = member_states.get(key, {})
            status, hint = state.get("status", "idle"), state.get("status_hint")
            if hint == "排队中" or (status == "idle" and key in queued_keys):
                status, hint = "queued", "排队中"
            elif status == "idle" and latest.get(key, {}).get("status") == "failed":
                status, hint = "failed", "失败"
            selected = (member_id, slot) == member_filter
            if slot is not None and status == "idle" and not selected:
                continue
            name = execution_name(member, slot)
            target = {**group_payload, "member_id": member_id}
            if slot is not None:
                target["instance_slot"] = slot
            hint = hint or ("全部槽位" if maximum > 1 and slot is None else "空闲")
            identity = [
                {"kind": "avatar", "name": name, "size": "xs", "tone": _identity(member)[0]},
                {"kind": "box", "grow": True, "children": [_text(name, "label", truncate=True)]},
                {"kind": "dot", "tone": tones.get(status, "muted"), "size": 5, "pulse": status == "running"},
                _text(hint, "caption", "muted"),
            ]
            if selected:
                identity.append({"kind": "icon", "name": "check", "tone": "accent", "size": 13})
            actions = [{
                "kind": "box", "key": f"filter-member-{key}", "action_id": "filter_member", "payload": target,
                "direction": "row", "align": "center", "gap": "xs", "grow": True, "radius": "md",
                "padding": "xs", "border": False, "children": identity,
                "tooltip": f"{'取消筛选' if selected else '查看'} {name} 的相关消息 · {hint}",
                "node_style": {**INTERACTIVE_STYLE, "radius": 8},
                **({"surface": "accent", "tone": "accent"} if selected else {}),
            }]
            session_id = state.get("session_id") or latest.get(key, {}).get("session_id")
            if session_id and status != "idle":
                actions.append(_button(
                    f"查看 {name} 的原会话", "open_session", payload={"session_id": session_id},
                    icon="external-link", tone="ghost", size="xs",
                ))
            if status in {"running", "waiting", "queued"} and hint != "停止中":
                actions.append(_button(
                    f"停止 {name}", "stop_member", payload=target, icon="square", tone="danger", size="xs",
                ))
            row = _row(actions, key=f"member-status-{key}", gap="none", wrap=False)
            rows.append((0 if selected else 1 if status != "idle" else 2, row))
    if rows:
        controls.append(_text("成员与活跃槽位", "caption", "muted"))
        if compact and len(rows) > 4:
            rows.sort(key=lambda item: item[0])
            rows = rows[:4]
        controls.extend(row for _, row in rows)
    if compact:
        controls.append(_button("展开全部筛选", "expand_surface", payload={**group_payload, "entry_id": "view_options"},
                                icon="panel-right", icon_only=False, tone="ghost", size="sm", full_width=True))
    return root


def build_members_card(group, members, executions, member_states):
    children = []
    root = {"kind": "column", "key": "members-card", "gap": "sm", "children": children}
    if not group:
        children.append(_text("先在左侧选择一个群聊", "caption", "muted"))
        return root
    payload = {"group_id": group["id"], "topic_id": group["topic_id"]}
    active = {}
    for execution in executions:
        key = execution_key(execution["id"], execution.get("instance_slot"))
        state = member_states.get(key, {})
        if state.get("status") in ("running", "waiting") or state.get("status_hint") == "排队中":
            active[execution["id"]] = state
    children.append(_row([_text(f"{len(members)} 位成员", "label"),
                          _text(f"{len(active)} 位活跃", "caption", "muted")], justify="between"))
    for member in sorted(members, key=lambda m: m["id"] not in active)[:4]:
        state = active.get(member["id"], member_states.get(member["id"], {}))
        name = member["display_name"]
        children.append({
            "kind": "box", "key": f"member-preview-{member['id']}", "direction": "row",
            "node_style": {**CARD_STYLE, **INTERACTIVE_STYLE, "padding": [6, 8]},
            "gap": "xs", "align": "center", "action_id": "filter_member",
            "tooltip": f"筛选 {name} 的消息", "payload": {**payload, "member_id": member["id"]},
            "children": [
                {"kind": "avatar", "name": name, "size": "xs", "tone": _identity(member)[0]},
                {"kind": "box", "grow": True, "children": [_text(name, "label", truncate=True)]},
                _text(state.get("status_hint") or "空闲", "caption",
                      "accent" if member["id"] in active else "muted", truncate=True),
            ],
        })
    children.append(_button("管理全部成员", "expand_surface", payload={**payload, "entry_id": "members"},
                            icon="panel-right", icon_only=False, tone="secondary", full_width=True, size="sm"))
    return root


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
            "发送", "send", key="composer-send", icon="arrow-up", icon_only=False, payload=send_payload,
            tone="primary", size="sm", include_input_keys=[COMPOSER_KEY],
        ))
    return _row(send_buttons, key="composer-actions", gap="xs", wrap=False)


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


def build_header_tools(group, members, *, active, view_active, members_active, view_mode, member_filter):
    current_filter = "主线" if view_mode == "main" else None
    if member_filter is not None:
        member_id, slot = member_filter
        member = next(member for member in members if member["id"] == member_id)
        current_filter = execution_name(member, slot)
    view_button = _button(
        "群聊视图", "view_options", icon="layers", size="md", popover_trigger=True, right_panel_trigger=True,
        tone="secondary" if view_active or current_filter else "ghost",
        tooltip=f"群聊视图（当前筛选：{current_filter}）" if current_filter else "群聊视图",
    )
    if group is None:
        return _row([view_button, {"kind": "context_actions"}], gap="xs", wrap=False)

    group_payload = {"group_id": group["id"], "topic_id": group["topic_id"]}
    overview = []
    if members:
        overview.append(_row([
            {"kind": "avatar", "name": member["display_name"], "size": "xs", "tone": _identity(member)[0],
             **({"overlap": True} if index else {})}
            for index, member in enumerate(members[:3])
        ], gap="none", wrap=False))
    overview.append(_text(f"{len(members)} 成员", "caption", "muted", truncate=True))
    if active:
        overview.append({"kind": "dot", "tone": "info", "size": 6, "pulse": True})
    member_overview = {
        "kind": "box", "key": "member-overview", "direction": "row",
        "align": "center", "gap": "xs", "surface": "inset", "radius": "full", "padding_x": "sm", "padding_y": "xs",
        "action_id": "members", "payload": group_payload, "right_panel_trigger": True,
        "node_style": {**INTERACTIVE_STYLE, "bg": "$tint.selected" if members_active else "$tint.soft",
                       "inner_highlight": True, "elevation": "card"},
        "popover_trigger": True, "children": overview,
    }
    tools = _row([view_button, {"kind": "context_actions"}], gap="xs", wrap=False)
    return _row([tools, member_overview], key="group-tools", gap="sm", wrap=False)


def build_main_view(
    group, members=(), messages=(), *, member_states=None,
    controls=(), decisions=(), composer_revision=0, composer_initial_value="", reply_to=None,
    referenced_messages=None, expanded_messages=(), earlier_count=0, has_later=False, active_control_index=0,
    executions=None, earlier_message=None, reading_revision=0,
    member_filter=None, hidden_replies=0, pinned_streaming=(), queue_items=(),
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
    # 决策通过外部助手提交，桌面只展示当前话题尚未解决的请求。
    for decision in decisions:
        details = [_row([_text("待拍板", "label", "accent"),
                         _text(decision["requester_name"], "caption", "muted", truncate=True)], wrap=False),
                   _text(decision["title"], "heading")]
        if decision["summary"]:
            details.append(_text(decision["summary"], max_lines=3))
        for option in decision["options"]:
            details.append({
                "kind": "box", "tooltip": option.get("description", ""),
                "children": [_text(("推荐 · " if option.get("recommended") else "· ") + option["label"],
                                   "caption", "accent" if option.get("recommended") else "muted")],
            })
        details.append(_text("请在外部助手中确认选择", "caption", "muted"))
        timeline_footer.append({
            "kind": "box", "key": f"decision-{decision['decision_id']}", "gap": "xs",
            "node_style": {**CARD_STYLE, "padding": 12, "elevation": "raised"}, "children": details,
        })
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
                {"kind": "avatar", "name": group["name"], "size": "lg", "tone": "accent"},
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
                    "fit_content": True, "padding_x": "sm", "padding_y": "xs", "border": True,
                    "surface": "accent" if member.get("is_lead") else "surface", "tone": tone,
                    "children": [
                        {"kind": "avatar", "name": name, "size": "xs", "tone": tone},
                        _text(f"@{name}", "label", tone), _text(f"· {detail}", "caption", "muted"),
                    ],
                })
            empty.extend([
                _row(chips, key="mention-members", justify="center", wrap=True),
                _text("输入需求，或点击上方成员开始协作", "caption", "muted", align="center"),
            ])
        else:
            empty = [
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
            item = {"value": member["display_name"], "label": member["display_name"], "tone": _identity(member)[0]}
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
                                  "detail": state.get("status_hint") or "已有会话"})
        items.append({"value": "all", "label": "全体成员", "detail": f"依次通知 {len(members)} 位成员"})
        composer["completions"] = [{"trigger": "@", "title": "提及群成员", "items": items}]

    return {**root, "children": [timeline, composer]}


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
    fields = [_row([
        _button("返回", cancel_action, payload=payload, icon="arrow-left", tone="ghost", size="xs"),
        _text(heading, "title"),
    ], wrap=False)]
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
            _button("取消", cancel_action, payload=payload, tone="ghost"),
            _button("保存", save_action, payload=payload, icon="check", icon_only=False, tone="primary",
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
        "kind": "column", "key": "panel-group-settings", "gap": "md",
        "children": [
            _text("群聊设置", "title"),
            _field("群名", {
                "kind": "input", "key": "gs_name", "label": "群名", "value": group["name"],
                "action_id": f"gs_text_{revision}",
            }),
            _field("绑定工作区", {
                "kind": "select", "key": "gs_workspace", "action_id": "gs_workspace",
                "selected": draft.get("workspace_id", workspace_id),
                "options": workspace_options, "placeholder": "请选择工作区",
            }),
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
            {
                "kind": "box", "direction": "row", "align": "center", "surface": "surface",
                "border": True, "padding": "sm", "radius": "md", "gap": "xs",
                "action_id": "open_history", "payload": payload, "children": [
                    {"kind": "icon", "name": "messages-square", "tone": "accent", "size": 16},
                    {"kind": "box", "grow": True, "children": [_text("历史话题与记录", "label", truncate=True)]},
                    _text(f"共 {topic_count} 个话题", "caption", "muted"),
                    {"kind": "icon", "name": "chevron-right", "tone": "muted", "size": 14},
                ],
            },
            _button("保存更改", "save_group_settings", payload=payload, icon="check", icon_only=False,
                    tone="primary", include_input_keys=["gs_name"]),
            {"kind": "divider"},
            _row([_button("归档群聊", "archive_group", payload=payload, icon="archive",
                          icon_only=False, tone="ghost", size="xs")], justify="center"),
        ],
    }


def build_right_panel(
    group, members=(), *, workspaces=None, runners=None, member_states=None, tab="members",
    member_form=None, group_settings=None, revision=0, context_warn_percent=70, executions=(),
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

    for member in members:
        member_id = member["id"]
        state = member_states.get(member_id, {})
        name = member["display_name"]
        maximum = member["max_concurrency"]
        payload = {"group_id": group["id"], "topic_id": group["topic_id"], "member_id": member_id}
        tone, role, _ = _identity(member)
        instances = [item for item in executions if item["id"] == member_id] if maximum > 1 else [member]
        bottom = []
        busy = False
        for instance in instances:
            slot = instance.get("instance_slot")
            key = execution_key(member_id, slot)
            usage = member_states.get(key, {})
            status = usage.get("status", "idle")
            hint = usage.get("status_hint") or "空闲"
            running = status in {"running", "waiting"}
            busy |= running
            status_tone = "warning" if status == "waiting" or hint == "排队中" else "info" if running else "muted"
            row = [
                {"kind": "dot", "tone": status_tone, "size": 5, "pulse": status_tone == "info"},
            ]
            if slot is not None:
                row.append(_text(f"槽位 {slot}", "caption"))
            row.append({"kind": "box", "grow": True, "children": [
                _text(hint, "caption", status_tone, truncate=True),
            ]})
            percent = usage.get("context_percent")
            if percent is not None:
                warning = percent > context_warn_percent
                row.extend([
                    {"kind": "box", "width": 62, "children": [{
                        "kind": "progress", "variant": "bar", "value": min(1, max(0, percent / 100)),
                        "tone": "warning" if warning else "accent", "tooltip": f"上下文占用 {percent:.0f}%",
                    }]},
                    _text(f"{percent:.0f}%", "caption", "warning" if warning else "muted"),
                ])
            else:
                row.append(_text("暂无用量", "caption", "muted"))
            if running or instance["session_id"]:
                target = {**payload, "instance_slot": slot} if slot else payload
                row.append(_button(
                    "停止" if running else "重置", "stop_member" if running else "reset_member",
                    payload=target, tone="ghost", size="xs", icon="square" if running else "rotate-cw",
                    disabled=hint == "停止中",
                ))
            bottom.append(_row(row, key=f"panel-instance-{key}", gap="xs", wrap=False))

        heading = [
            {"kind": "avatar", "name": name, "size": "xs", "tone": tone},
            {"kind": "box", "grow": True, "children": [_text(name, "label", truncate=True)]},
            {"kind": "badge", "label": role, "tone": tone},
            _button("成员操作", icon="ellipsis", tone="ghost", size="xs", key=f"member-menu-{member_id}",
                    menu_items=[
                        {"label": "编辑", "action_id": "edit_member", "payload": payload, "icon": "pencil"},
                        {"label": "存为模版", "action_id": "save_member_as_template", "payload": payload, "icon": "copy"},
                        {"label": "移除", "action_id": "remove_member", "payload": payload,
                         "icon": "trash-2", "tone": "danger", "disabled": busy},
                    ]),
        ]

        runner = runners.get(member["runner_id"], {})
        model = member["model"] or state.get("model") or runner.get("default_model")
        thinking = member_max_thinking_level(runner, model, member["thinking_level"]) or member["thinking_level"]
        metadata = [runner.get("display_name", member["runner_id"]), model or "默认模型"]
        if thinking:
            metadata.append(f"最大 {thinking}")
        if maximum > 1:
            metadata.append(f"×{maximum}")
        card = [_row(heading, gap="xs", wrap=False), _text(" · ".join(metadata), "caption", "muted", max_lines=2)]
        tags = []
        if member["permission_mode"] is not None:
            label, tone = PERMISSION_PRESENTATION[member["permission_mode"]]
            tags.append({"kind": "badge", "label": label, "tone": tone})
        if tier := _service_tier_label(runner, member["model"], member["service_tier"]):
            tags.append({"kind": "badge", "label": tier, "tone": "info"})
        if tags:
            card.append(_row(tags, gap="xs"))
        card.append(_row([
            _text(f"已创建 {len(instances)}/{maximum}" if maximum > 1 else "当前会话", "caption", "muted"),
            _text("上下文占用", "caption", "muted"),
        ], justify="between", wrap=False))
        children.append({
            "kind": "box", "key": f"panel-member-{member_id}", "surface": "surface", "border": True,
            "node_style": {**CARD_STYLE, **INTERACTIVE_STYLE},
            "radius": "md", "padding": "sm", "gap": "xs", "children": [*card, *bottom],
        })
    if members:
        children.append(_row([
            {"kind": "icon", "name": "circle-alert", "tone": "warning", "size": 13},
            _text(f"上下文占用超过 {context_warn_percent}% 时提醒", "caption", "muted"),
        ], gap="xs"))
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
