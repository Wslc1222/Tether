"""群聊的 GPUI 声明式界面，由 Tether 宿主渲染。"""

from datetime import datetime

from store import execution_key, execution_name, same_member_selection
from zlib import crc32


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
        node.update(icon=icon, icon_only=icon_only, tooltip=label)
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


def _tail_preview(content, limit=60):
    for line in reversed(content.splitlines()):
        stripped = " ".join(line.split())
        if stripped:
            return stripped if len(stripped) <= limit else f"{stripped[:limit - 1]}…"
    return _preview(content, limit=limit)


def build_track_preview(track_key, message, state):
    status = (state or {}).get("status", "idle")
    if status == "waiting":
        text = (state or {}).get("status_hint") or "待审批"
        tone = "warning"
    elif message and message["status"] == "streaming":
        if message.get("tool_hint"):
            text = f'› {_preview(message["tool_hint"], 48)}'
        elif message.get("content"):
            text = _tail_preview(message["content"], 56)
        else:
            text = "正在思考…"
        tone = "muted"
    elif message:
        text = _message_preview(message, 56) or "…"
        tone = "muted"
    else:
        text = "空闲会话"
        tone = "muted"
    return _text(text, "caption", tone, key=f"track-preview-{track_key}", truncate=True)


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
                status.append({"kind": "dot", "tone": "info", "size": 6})
            elif group["unread_count"]:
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


def build_message_card(message, member=None, reply_to=None, member_state=None, *, show_quote=True):
    message_id = message["id"]
    key = f"msg-{message_id}"
    group_payload = {"group_id": message["group_id"]}
    sender_type = message["sender_type"]
    if sender_type == "system":
        return _row([
            {"kind": "box", "grow": True, "children": [{"kind": "divider"}]},
            {"kind": "badge", "label": _display_content(message), "tone": "muted", "icon": "rotate-cw"},
            {"kind": "box", "grow": True, "children": [{"kind": "divider"}]},
        ], key=key, align="center", gap="sm", wrap=False)

    created_at = datetime.fromtimestamp(message["created_at_ms"] / 1000)
    timestamp = _text(created_at.strftime("%H:%M"), "caption", "muted", truncate=True)
    reply_button = _button(
        "引用", "reply", payload={**group_payload, "msg_id": message_id}, icon="reply", tone="ghost", size="xs",
    )
    body = []
    quoted_id = message["reply_to_msg_id"]
    if quoted_id and show_quote:
        quote = f"消息 #{quoted_id}"
        if reply_to:
            quote = _message_preview(reply_to)
            if reply_to["sender_type"] != "user":
                quote = f'{reply_to["sender_name"]} · {quote}'
        body.append({
            "kind": "box", "surface": "surface" if sender_type == "user" else "inset",
            "accent_bar": True, "tone": "accent",
            "fit_content": True, "max_width": 560,
            "padding": "xs", "radius": "sm",
            "children": [_text(quote, "caption", "muted", truncate=True)],
        })

    images = message.get("images", ())
    thumbnails = _row([
        {
            "kind": "image", "key": f"{key}-image-{index}", "path": image["path"],
            "media_type": image["media_type"], "alt": image.get("filename") or "图片",
            "max_width": 220, "max_height": 160, "radius": "md",
        }
        for index, image in enumerate(images)
    ], gap="xs", wrap=True) if images else None
    if sender_type == "user":
        if message["content"]:
            body.append(_text(message["content"], key=f"{key}-body"))
        if thumbnails:
            body.append(thumbnails)
        return {
            "kind": "column", "key": key, "gap": "xs", "children": [
                _row([{
                    "kind": "box", "surface": "inset", "border": True, "fit_content": True, "max_width": 520,
                    "radius": "lg", "padding": "sm", "gap": "xs",
                    "children": body,
                }], justify="end", wrap=False),
                _row([reply_button, timestamp], justify="end", gap="xs", wrap=False),
            ],
        }

    member = member or {}
    member_state = member_state or {}
    session_id = message.get("session_id", member.get("session_id"))
    model = message.get("model")
    if not model and session_id == member.get("session_id"):
        model = member_state.get("model") or member.get("model")
    sender = message["sender_name"] or ("大脑" if sender_type == "brain" else "成员")
    metadata = [
        {"kind": "avatar", "name": sender, "size": "xs", "tone": _member_tone(member, sender_type)},
        _text(sender, "label", truncate=True),
    ]
    if sender_type == "brain":
        metadata.append({"kind": "badge", "label": "大脑", "tone": "brain"})
    elif member.get("is_lead"):
        metadata.append({"kind": "badge", "label": "Lead", "tone": "accent"})
    if model:
        metadata.append(_text(model, "mono", "muted", truncate=True))
    if sender_type == "member" and (thinking_level := message.get("thinking_level")):
        metadata.append({"kind": "badge", "label": thinking_level, "tone": "muted"})

    status = message["status"]
    tool_hint = message["tool_hint"]
    if status == "streaming":
        waiting = member_state.get("status") == "waiting"
        metadata.append({
            "kind": "badge", "label": (member_state.get("status_hint") or "待审批") if waiting else "生成中",
            "tone": "warning" if waiting else "info", "dot": True,
        })
        if tool_hint:
            body.append(_text(f"› {_preview(tool_hint)}", "caption", "muted", truncate=True))
    if message["content"]:
        body.append({"kind": "markdown", "key": f"{key}-body", "content": message["content"]})
    if thumbnails:
        body.append(thumbnails)
    if status in {"failed", "cancelled"}:
        body.append(_text(
            (tool_hint or "回复失败") if status == "failed" else "已停止", "caption",
            "danger" if status == "failed" else "muted",
        ))
    if status != "streaming":
        actions = [reply_button]
        if session_id:
            actions.append(_button(
                "查看原会话", "open_session", payload={"session_id": session_id},
                icon="external-link", tone="ghost", size="xs",
            ))
        body.append(_row([_row(actions, gap="xs"), timestamp], justify="between", gap="xs", wrap=False))

    return {
        "kind": "column", "key": key, "gap": "xs", "children": [
            _row(metadata, gap="xs"),
            *body,
        ],
    }


def _control_banner(control, position):
    member = control["member"]
    name = execution_name(member, member.get("instance_slot"))
    approval = control["approval"]
    if approval:
        session_id = approval["session_id"]
        key = f'approval-{approval["approval_id"]}'
        buttons = [
            _button(
                option["label"], "respond_approval",
                payload={"session_id": session_id, "approval_id": approval["approval_id"],
                         "option_id": option["id"]},
                tone="secondary" if option["allow"] else "ghost",
                size="xs",
            )
            for option in approval["options"]
        ]
        if not any(not option["allow"] for option in approval["options"]):
            buttons.append(_button(
                "拒绝", "respond_approval",
                payload={"session_id": session_id, "approval_id": approval["approval_id"],
                         "option_id": None},
                tone="ghost", size="xs",
            ))
        detail = approval.get("detail")
        children = [_text(f"{name} · 待审批{position}", "label", "warning"), _text(approval["title"])]
        if detail:
            children.append(_text(_preview(detail, 200), "caption", "muted", truncate=True))
    else:
        question = control["question"]
        questions = question["questions"]
        single = questions[0] if len(questions) == 1 else None
        session_id = question["session_id"]
        key = f'question-{question["question_id"]}'
        buttons = []
        if single and not single["multi_select"] and not single["secret"]:
            buttons.extend(
                _button(
                    option["label"], "answer_question",
                    payload={
                        "session_id": session_id,
                        "question_id": question["question_id"],
                        "answers": [{"id": single["id"], "selected": [option["value"]]}],
                    },
                    tone="secondary", size="xs",
                )
                for option in single["options"]
            )
        prompt = single["prompt"] if single else question.get("message") or "有多项问题待回答"
        children = [_text(f"{name} · 待回答{position}", "label", "warning"), _text(prompt)]
    buttons.append(_button(
        "查看原会话", "open_session", payload={"session_id": session_id},
        icon="external-link", tone="ghost", size="xs",
    ))
    return {
        "kind": "box", "key": key, "surface": "warning", "border": True, "tone": "warning",
        "padding": "sm", "radius": "lg", "gap": "xs",
        "children": [*children, _row(buttons, gap="xs")],
    }


def _format_date_label(timestamp_ms, today):
    if timestamp_ms is None:
        return ""
    message_date = datetime.fromtimestamp(timestamp_ms / 1000).date()
    days_ago = (today - message_date).days
    return {0: "今天", 1: "昨天"}.get(days_ago, f"{message_date.month}月{message_date.day}日")


def _build_message_list(
    messages, *, members_by_id, references, member_states, adjacent_replies, today, key_prefix="",
):
    cards = []
    previous_is_ai = False
    previous_date = None
    for message in messages:
        sender_type = message["sender_type"]
        is_ai = sender_type in {"member", "brain"}
        message_date = datetime.fromtimestamp(message["created_at_ms"] / 1000).date()
        if message_date != previous_date:
            label = _format_date_label(message["created_at_ms"], today)
            cards.append(_row([
                {"kind": "badge", "label": label, "tone": "muted"},
            ], key=f"{key_prefix}date-{message_date.isoformat()}", justify="center"))
        elif is_ai and previous_is_ai:
            cards.append({"kind": "divider", "key": f'msg-divider-{message["id"]}'})
        sender_id = message["sender_id"] if sender_type == "member" else None
        cards.append(build_message_card(
            message,
            members_by_id.get(sender_id),
            references.get(message["reply_to_msg_id"]),
            member_states.get(execution_key(sender_id, message.get("instance_slot"))),
            show_quote=message["id"] not in adjacent_replies,
        ))
        previous_is_ai = is_ai
        previous_date = message_date
    return cards


def _build_old_topic(
    topic, *, group_payload, members_by_id, references, member_states, adjacent_replies, today,
):
    topic_id = topic["id"]
    label = f"话题 {topic['ordinal']}"
    date_label = _format_date_label(topic.get("last_message_at_ms"), today)
    count_badge = {"kind": "badge", "label": f"{topic['message_count']} 条消息", "tone": "muted"}
    topic_payload = {**group_payload, "topic_id": topic_id}
    meta = [*([_text(date_label, "caption", "muted", truncate=True)] if date_label else []), count_badge]
    if not topic.get("expanded"):
        return {
            "kind": "box", "key": f"topic-bar-{topic_id}", "direction": "row",
            "align": "center", "justify": "between", "surface": "inset", "border": True,
            "radius": "md", "padding": "sm", "gap": "sm", "wrap": False,
            "action_id": "toggle_topic", "payload": topic_payload, "tooltip": f"展开{label}",
            "children": [
                _row([
                    {"kind": "icon", "name": "chevron-right", "tone": "muted", "size": 14},
                    _text(label, "label", "muted", truncate=True),
                ], gap="xs", grow=True, wrap=False),
                _row(meta, gap="xs", wrap=False),
            ],
        }

    children = [
        {
            "kind": "box", "key": f"topic-bar-{topic_id}", "direction": "row",
            "align": "center", "justify": "between", "padding": "xs", "gap": "sm", "wrap": False,
            "action_id": "toggle_topic", "payload": topic_payload, "tooltip": f"收起{label}",
            "children": [
                _row([
                    {"kind": "icon", "name": "chevron-down", "tone": "muted", "size": 14},
                    _text(label, "label", truncate=True),
                ], gap="xs", grow=True, wrap=False),
                _row([*meta, _text("收起", "caption", "muted")], gap="xs", wrap=False),
            ],
        },
        {"kind": "divider"},
    ]
    topic_earlier = topic.get("earlier_count", 0)
    if topic_earlier > 0:
        children.append(_row([
            _button(
                f"加载更早的消息（剩余 {topic_earlier} 条）", "load_earlier",
                key=f"load-earlier-{topic_id}", payload=topic_payload, tone="ghost", size="xs",
            ),
        ], key=f"load-earlier-row-{topic_id}", justify="center"))
    topic_messages = topic.get("messages") or ()
    if topic_messages:
        children.extend(_build_message_list(
            topic_messages,
            members_by_id=members_by_id, references=references,
            member_states=member_states, adjacent_replies=adjacent_replies,
            today=today, key_prefix=f"topic-{topic_id}-",
        ))
    elif topic.get("byte_capped"):
        children.append(_text(
            "当前画面内容较多，请先收起其他展开的话题后再查看", "caption", "muted", align="center",
        ))
    else:
        children.append(_text("该话题暂无消息", "caption", "muted", align="center"))
    if topic.get("has_later"):
        children.append(_row([
            _button(
                "返回该话题最新消息", "load_latest",
                key=f"load-latest-{topic_id}", payload=topic_payload, tone="ghost", size="xs",
            ),
        ], key=f"load-latest-row-{topic_id}", justify="center"))
    return {
        "kind": "box", "key": f"topic-section-{topic_id}", "surface": "surface", "border": True,
        "radius": "lg", "padding": "sm", "gap": "md", "children": children,
    }


def _build_track_rail(group_payload, tracks, *, active_count, focused_track):
    all_selected = focused_track is None
    all_badge = (
        {"kind": "badge", "label": f"{active_count} 处理中", "tone": "info", "dot": True}
        if active_count > 0
        else _text(f"{len(tracks)} 轨道", "caption", "muted", truncate=True)
    )
    all_card = {
        "kind": "box", "key": "track-all", "direction": "row", "align": "center",
        "justify": "between", "padding": "xs", "radius": "md", "gap": "xs", "wrap": False,
        "surface": "accent" if all_selected else "surface",
        "border": not all_selected,
        "action_id": "focus_track", "payload": {**group_payload, "track_key": None},
        "children": [_text("全部群聊", "label", truncate=True), all_badge],
    }

    running_tracks = [item for item in tracks if item["state"].get("status") in {"running", "waiting"}]
    idle_tracks = [item for item in tracks if item["state"].get("status") not in {"running", "waiting"}]
    items = []
    if running_tracks:
        items.append({"kind": "box", "padding_x": "xs", "children": [
            _text(f"进行中 · {len(running_tracks)}", "caption", "muted"),
        ]})
        for track in running_tracks:
            key = track["key"]
            member = track["member"]
            state = track["state"]
            latest = track.get("latest_message")
            slot = member.get("instance_slot")
            name = execution_name(member, slot)
            selected = key == focused_track
            waiting = state.get("status") == "waiting"
            thinking = (latest or {}).get("thinking_level") or state.get("thinking_level")
            status_label = state.get("status_hint") or ("待审批" if waiting else "生成中")
            meta = [_text(status_label, "caption", "warning" if waiting else "info", truncate=True)]
            if thinking:
                meta.append({"kind": "badge", "label": thinking, "tone": "muted"})
            items.append({
                "kind": "box", "key": f"track-{key}", "gap": "xs", "padding": "xs", "radius": "md",
                "surface": "accent" if selected else ("warning" if waiting else "surface"),
                "border": not selected,
                **({"tone": "warning"} if waiting and not selected else {}),
                "action_id": "focus_track", "payload": {**group_payload, "track_key": key},
                "children": [
                    _row([
                        {"kind": "dot", "tone": "warning" if waiting else _member_tone(member), "size": 6},
                        _text(name, "label", truncate=True),
                    ], gap="xs", wrap=False),
                    _row(meta, gap="xs", wrap=False),
                    build_track_preview(key, latest, state),
                ],
            })
    if idle_tracks:
        if running_tracks:
            items.append({"kind": "divider"})
        items.append({"kind": "box", "padding_x": "xs", "children": [
            _text(f"最近会话 · {len(idle_tracks)}", "caption", "muted"),
        ]})
        for track in idle_tracks:
            key = track["key"]
            member = track["member"]
            state = track["state"]
            latest = track.get("latest_message")
            slot = member.get("instance_slot")
            name = execution_name(member, slot)
            selected = key == focused_track
            time_label = (
                datetime.fromtimestamp(latest["created_at_ms"] / 1000).strftime("%H:%M")
                if latest else "空闲"
            )
            items.append({
                "kind": "box", "key": f"track-{key}", "padding": "xs", "radius": "md", "gap": "xs",
                **({"surface": "accent"} if selected else {}),
                "action_id": "focus_track", "payload": {**group_payload, "track_key": key},
                "children": [
                    _row([
                        _row([
                            {"kind": "dot", "tone": _member_tone(member), "size": 6},
                            _text(name, "label", truncate=True),
                        ], gap="xs", grow=True, wrap=False),
                        _text(time_label, "caption", "muted", truncate=True),
                    ], justify="between", gap="xs", wrap=False),
                    build_track_preview(key, latest, state),
                ],
            })

    return {
        "kind": "box", "key": "track-rail", "width": 244, "surface": "lane",
        "padding": "sm", "gap": "sm", "border": False,
        "children": [
            all_card,
            {
                "kind": "scroll", "key": "track_scroll", "grow": True,
                "children": [{"kind": "column", "gap": "xs", "children": items}],
            },
        ],
    }


def _build_focus_bar(group_payload, focused_track):
    member = focused_track["member"]
    state = focused_track["state"]
    latest = focused_track.get("latest_message")
    slot = member.get("instance_slot")
    name = execution_name(member, slot)
    status = state.get("status", "idle")
    waiting = status == "waiting"
    model = state.get("model") or member.get("model")
    thinking = (latest or {}).get("thinking_level") or state.get("thinking_level")
    left = [
        {"kind": "avatar", "name": name, "size": "xs", "tone": _member_tone(member)},
        _text(name, "label", truncate=True),
    ]
    if member.get("is_lead"):
        left.append({"kind": "badge", "label": "Lead", "tone": "accent"})
    if model:
        left.append(_text(model, "mono", "muted", truncate=True))
    if thinking:
        left.append({"kind": "badge", "label": thinking, "tone": "muted"})
    if status in {"running", "waiting"}:
        left.append({
            "kind": "badge",
            "label": (state.get("status_hint") or "待审批") if waiting else "生成中",
            "tone": "warning" if waiting else "info", "dot": True,
        })
    else:
        left.append({"kind": "badge", "label": "空闲", "tone": "muted"})

    actions = []
    if member.get("session_id"):
        actions.append(_button(
            "查看原会话", "open_session", payload={"session_id": member["session_id"]},
            icon="external-link", tone="ghost", size="xs",
        ))
    if status in {"running", "waiting"}:
        stop_payload = {**group_payload, "member_id": member["id"]}
        if slot is not None:
            stop_payload["instance_slot"] = slot
        actions.append(_button("停止", "stop_member", payload=stop_payload, icon="square", tone="danger", size="xs"))
    actions.append(_button(
        "返回全部", "focus_track", payload={**group_payload, "track_key": None},
        icon="arrow-left", tone="ghost", size="xs",
    ))
    return {
        "kind": "box", "key": "track-focus-bar", "direction": "row", "align": "center",
        "justify": "between", "surface": "inset", "padding_x": "md", "padding_y": "xs", "gap": "sm", "wrap": False,
        "children": [_row(left, gap="xs", grow=True, wrap=False), _row(actions, gap="xs", wrap=False)],
    }


def build_main_view(
    group, members=(), messages=(), *, workspace_name="", member_states=None,
    controls=(), composer_revision=0, reply_to=None, active=False,
    referenced_messages=None, adjacent_replies=(), earlier_count=0, has_later=False, active_control_index=0,
    executions=None, can_start_topic=False, old_topics=(), earlier_topics_count=0, topic_separator=None,
    tracks=(), show_track_rail=False, focused_track=None, pinned_streaming=(),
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

    group_payload = {"group_id": group["id"]}
    member_states = member_states or {}
    members_by_id = {member["id"]: member for member in members}
    executions = members if executions is None else executions
    active_members = [
        (member, state)
        for member in executions
        if (state := member_states.get(execution_key(member["id"], member.get("instance_slot")), {})
            ).get("status") in {"running", "waiting"}
    ]
    active_count = len(active_members)
    focused_entry = next((item for item in tracks if item["key"] == focused_track), None) if focused_track else None
    focused_busy = focused_entry is not None and focused_entry["state"].get("status") in {"running", "waiting"}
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
    header_right = []
    if tracks:
        header_right.append(_button(
            "收起轨道栏" if show_track_rail else "展开轨道栏", "toggle_track_rail",
            payload=group_payload, icon="layers",
            tone="secondary" if show_track_rail else "ghost", size="xs",
        ))
    header_right.append(_button(
        "新话题", "new_topic", payload=group_payload, icon="rotate-cw", tone="ghost", size="xs",
        disabled=not can_start_topic,
    ))
    if active or active_count:
        overview.append({"kind": "dot", "tone": "info", "size": 6})
        if active_count >= 2:
            overview.append(_text(f"{active_count} 位处理中", "caption", "info", truncate=True))
        if not focused_busy or active_count >= 2:
            header_right.append(_button(
                "全部停止" if active_count >= 2 else "停止", "stop_group", payload=group_payload,
                icon="square", icon_only=active_count < 2, tone="danger", size="xs",
            ))
    header_right.append({
        "kind": "box", "key": "member-overview", "direction": "row",
        "align": "center", "gap": "xs", "surface": "inset", "radius": "full", "padding_x": "sm", "padding_y": "xs",
        "action_id": "toggle_right_panel", "payload": group_payload, "right_panel_trigger": True,
        "children": overview,
    })
    header = {
        "kind": "box", "key": "group-header", "direction": "row", "align": "center",
        "justify": "between", "height": 40, "padding_x": "md", "padding_y": "none", "gap": "sm", "wrap": False,
        "children": [header_left, _row(header_right, gap="xs", wrap=False)],
    }

    references = dict(referenced_messages or {})
    for topic in old_topics:
        for message in topic.get("messages") or ():
            references[message["id"]] = message
    references.update({message["id"]: message for message in messages})
    references.update({message["id"]: message for message in pinned_streaming})
    today = datetime.now().date()
    message_cards = []
    if not focused_entry:
        if earlier_topics_count > 0:
            message_cards.append(_row([
                _button(
                    f"加载更早的话题（剩余 {earlier_topics_count} 个）", "load_earlier_topics",
                    key="load-earlier-topics", payload=group_payload, tone="ghost", size="xs",
                ),
            ], key="load-earlier-topics-row", justify="center"))
        for topic in old_topics:
            message_cards.append(_build_old_topic(
                topic,
                group_payload=group_payload, members_by_id=members_by_id,
                references=references, member_states=member_states,
                adjacent_replies=adjacent_replies, today=today,
            ))
        if topic_separator is not None:
            message_cards.append(build_message_card(topic_separator))
    if earlier_count > 0:
        message_cards.append(_row([
            _button(
                f"加载更早的消息（剩余 {earlier_count} 条）", "load_earlier",
                key="load-earlier", payload=group_payload, tone="ghost", size="xs",
            ),
        ], key="load-earlier-row", justify="center"))
    message_cards.extend(_build_message_list(
        messages,
        members_by_id=members_by_id, references=references,
        member_states=member_states, adjacent_replies=adjacent_replies, today=today,
    ))
    if pinned_streaming and not focused_entry:
        message_cards.append(_row([
            {"kind": "box", "grow": True, "children": [{"kind": "divider"}]},
            {"kind": "badge", "label": f"{len(pinned_streaming)} 条较早回复生成中", "tone": "info", "dot": True},
            {"kind": "box", "grow": True, "children": [{"kind": "divider"}]},
        ], key="pinned-streaming-banner", align="center", gap="sm", wrap=False))
        for index, message in enumerate(pinned_streaming):
            if index:
                message_cards.append({"kind": "divider", "key": f'pinned-divider-{message["id"]}'})
            sender_id = message["sender_id"] if message["sender_type"] == "member" else None
            message_cards.append(build_message_card(
                message,
                members_by_id.get(sender_id),
                references.get(message["reply_to_msg_id"]),
                member_states.get(execution_key(sender_id, message.get("instance_slot"))),
                show_quote=True,
            ))
    if has_later:
        message_cards.append(_row([
            _button(
                "返回最新消息", "load_latest",
                key="load-latest", payload=group_payload, tone="ghost", size="xs",
            ),
        ], key="load-latest-row", justify="center"))
    empty = not message_cards
    if empty:
        if focused_entry:
            focused_name = execution_name(focused_entry["member"], focused_entry["member"].get("instance_slot"))
            message_cards.append({
                "kind": "column", "key": "chat-empty", "align": "center", "gap": "sm",
                "children": [
                    _text(f"{focused_name} 暂无本话题消息", "title", align="center"),
                    _text("可在下方直接发消息给该轨道，或返回全部群聊。", "caption", "muted", align="center"),
                ],
            })
        else:
            guidance = _text(
                "发送消息，或 @成员 发起协作。" if members else "在右侧面板添加成员后，即可发起协作。",
                "caption", "muted", align="center",
            )
            message_cards.append({
                "kind": "column", "key": "chat-empty", "align": "center", "gap": "sm",
                "children": [_text("还没有消息", "title", align="center"), guidance],
            })
    chat_scroll = {
        "kind": "scroll", "key": "chat_scroll", "grow": True, "stick_to_bottom": True,
        "children": [{
            "kind": "box", "key": "chat-lane", "align": "center", "padding": "md", "grow": empty,
            "children": [{
                "kind": "box", "key": "chat-flow", "max_width": 720, "gap": "md", "grow": empty,
                **({"justify": "center"} if empty else {}),
                "children": message_cards,
            }],
        }],
    }

    composer_stack = []
    if controls:
        control_count = len(controls)
        active_control_index %= control_count
        position = f" ({active_control_index + 1}/{control_count})" if control_count > 1 else ""
        composer_stack.append({
            "kind": "scroll", "key": "composer-banners", "max_height": 180,
            "children": [_control_banner(controls[active_control_index], position)],
        })
        if control_count > 1:
            next_control = controls[(active_control_index + 1) % control_count]
            next_member = next_control["member"]
            next_name = execution_name(next_member, next_member.get("instance_slot"))
            composer_stack.append({
                "kind": "box", "key": "controls-collapsed", "direction": "row", "align": "center",
                "justify": "between", "surface": "warning", "border": True, "tone": "warning",
                "radius": "md", "padding": "xs", "gap": "xs",
                "children": [
                    _text(f"还有 {control_count - 1} 项待处理：{next_name}", "caption", "warning", truncate=True),
                    _button("切换查看", "next_control", payload=group_payload, icon="arrow-right", tone="ghost", size="xs"),
                ],
            })

    if active_count >= 2 and not show_track_rail:
        activity = [_text("处理中", "caption", "muted")]
        for member, state in active_members:
            waiting = state["status"] == "waiting"
            hint = state.get("status_hint") or ("待审批" if waiting else "生成中")
            slot = member.get("instance_slot")
            key = execution_key(member["id"], slot)
            activity.append({
                "kind": "box", "key": f"concurrent-{key}",
                "direction": "row", "align": "center",
                "surface": "warning" if waiting else "inset", "border": True,
                **({"tone": "warning"} if waiting else {}),
                "radius": "full", "padding": "xs", "gap": "xs",
                "action_id": "focus_track", "payload": {**group_payload, "track_key": key},
                "children": [
                    {"kind": "dot", "tone": _member_tone(member), "size": 6},
                    _text(f"{execution_name(member, slot)} · {hint}", "caption", truncate=True),
                ],
            })
        composer_stack.append(_row(activity, key="concurrent-runners", gap="xs", wrap=True))

    composer_children = []
    if reply_to:
        preview = _message_preview(reply_to)
        label = (f"回复：{preview}" if reply_to["sender_type"] == "user"
                 else f'回复 {reply_to["sender_name"]} · {preview}')
        composer_children.append({
            "kind": "box", "key": "composer-reply", "direction": "row", "align": "center",
            "justify": "between", "surface": "inset", "accent_bar": True, "tone": "accent",
            "radius": "sm", "padding": "xs", "gap": "xs",
            "children": [
                _text(label, "caption", "muted", truncate=True),
                _button("取消引用", "cancel_reply", payload=group_payload,
                        icon="close", tone="ghost", size="xs"),
            ],
        })

    lead = members_by_id.get(group["lead_member_id"])
    recipient = (members_by_id.get(reply_to["sender_id"])
                 if reply_to and reply_to["sender_type"] == "member" else None)
    if recipient:
        placeholder = f'回复 {reply_to["sender_name"]}，输入 @ 提及成员…'
    elif focused_entry and not reply_to:
        focused_name = execution_name(focused_entry["member"], focused_entry["member"].get("instance_slot"))
        placeholder = f"发给 {focused_name}，输入 @ 提及成员…"
    elif lead and not reply_to:
        placeholder = f'发给 {lead["display_name"]}，输入 @ 提及成员…'
    else:
        placeholder = "输入消息或 @ 提及成员…" if members else "输入消息…"
    textarea = {
        "kind": "textarea", "key": COMPOSER_KEY, "value": "",
        "action_id": f"send:{group['id']}:{group['topic_start_msg_id']}",
        "placeholder": placeholder, "borderless": True, "rows": 1, "max_rows": 6,
        "submit_on_enter": True, "emit_on_change": False, "revision": composer_revision, "allow_images": True,
    }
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
        textarea["completions"] = [{"trigger": "@", "title": "提及群成员", "items": items}]

    composer_children.extend([
        textarea,
        _row([
            _button("添加图片", icon="image", tone="ghost", size="xs", pick_images_for_key=COMPOSER_KEY),
            _button("发送", "send", key="composer-send", icon="arrow-up",
                    payload={**group_payload, "topic_start_msg_id": group["topic_start_msg_id"]},
                    tone="primary", size="sm", include_input_keys=[COMPOSER_KEY]),
        ], key="composer-actions", justify="between", gap="xs", wrap=False),
    ])
    composer_stack.append({
        "kind": "box", "key": "group-composer", "surface": "surface", "border": True,
        "radius": "lg", "padding": "sm", "gap": "xs", "children": composer_children,
    })

    composer_dock = {
        "kind": "box", "key": "composer-dock", "align": "center", "padding": "sm",
        "children": [{
            "kind": "box", "key": "composer-stack", "max_width": 720,
            "gap": "sm", "children": composer_stack,
        }],
    }
    chat_column_children = []
    if focused_entry:
        chat_column_children.extend([_build_focus_bar(group_payload, focused_entry), {"kind": "divider"}])
    chat_column_children.extend([chat_scroll, composer_dock])

    if show_track_rail and tracks:
        rail = _build_track_rail(
            group_payload, tracks, active_count=active_count,
            focused_track=focused_entry["key"] if focused_entry else None,
        )
        body = {
            "kind": "box", "key": "main-body", "direction": "row", "align": "stretch",
            "grow": True, "gap": "none", "wrap": False,
            "children": [
                rail,
                {"kind": "divider", "orientation": "vertical"},
                {"kind": "column", "key": "chat-column", "grow": True, "gap": "none", "children": chat_column_children},
            ],
        }
        return {**root, "children": [header, {"kind": "divider"}, body]}

    return {
        **root,
        "children": [header, {"kind": "divider"}, *chat_column_children],
    }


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


def _build_group_settings(group, workspaces, draft, revision):
    payload = {"group_id": group["id"]}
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
                        _text("对话摘要", "label"),
                        _button("清空摘要", "clear_summary", payload=payload, icon="trash-2", tone="ghost", size="xs"),
                    ], justify="between", wrap=False),
                    {"kind": "markdown", "key": "group-summary", "content": summary},
                ],
            }] if summary else []),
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
    templates=(),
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
        children.append(_build_group_settings(group, workspaces or {}, group_settings or {}, revision))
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
    for member in members:
        member_id = member["id"]
        state = member_states.get(member_id, {})
        name = member["display_name"]
        session_id = member["session_id"]
        context = state.get("context_percent")
        warn = session_id and context is not None and context > context_warn_percent
        busy = state.get("status") in {"running", "waiting"}
        maximum = member.get("max_concurrency", 1)
        payload = {"group_id": group["id"], "member_id": member_id}
        heading = [
            {"kind": "avatar", "name": name, "size": "xs", "tone": _member_tone(member)},
            _text(name, "label", truncate=True),
        ]
        if member["is_lead"]:
            heading.append({"kind": "badge", "label": "Lead", "tone": "accent"})
        permission_label, permission_tone = PERMISSION_PRESENTATION[member["permission_mode"]]
        heading.append({"kind": "badge", "label": permission_label, "tone": permission_tone})
        if maximum > 1:
            heading.append({"kind": "badge", "label": f"×{maximum}", "tone": "info"})
        runner = runners.get(member["runner_id"], {})
        model = member["model"] or state.get("model") or runner.get("default_model")
        thinking = member_max_thinking_level(runner, model, member["thinking_level"]) or member["thinking_level"]
        model_summary = f"{runner.get('display_name', member['runner_id'])} · {model or '默认模型'}"
        card = [_row(heading, gap="xs"), _text(model_summary, "mono", "muted", truncate=True)]
        details = []
        if thinking:
            details.append(f"最大 {thinking}")
        if tier := _service_tier_label(runner, member["model"], member["service_tier"]):
            details.append(tier)
        if details:
            card.append(_text(" · ".join(details), "mono", "muted", max_lines=2))
        if maximum > 1:
            instances = [item for item in executions if item["id"] == member_id]
            visible_instances = []
            for instance in instances:
                slot = instance["instance_slot"]
                key = execution_key(member_id, slot)
                instance_state = member_states.get(key, {})
                instance_busy = instance_state.get("status") in {"running", "waiting"}
                busy |= instance_busy
                if not instance["session_id"] and not instance_busy:
                    continue
                instance_payload = {**payload, "instance_slot": slot}
                instance_context = instance_state.get("context_percent")
                row = [_row([
                    _text(execution_name(instance, slot), "label", truncate=True),
                    {"kind": "spacer", "size": "flex"},
                    _button("停止" if instance_busy else "重置", "stop_member" if instance_busy else "reset_member",
                            payload=instance_payload, tone="ghost", size="xs",
                            icon="square" if instance_busy else "rotate-cw"),
                ], gap="xs", wrap=False)]
                if instance_busy:
                    row.append(_text(instance_state["status_hint"], "caption",
                                     "warning" if instance_state["status"] == "waiting" else "info"))
                elif instance_context is not None:
                    row.append({
                        "kind": "progress", "label": "上下文占用", "value": min(instance_context / 100, 1),
                        "value_label": f"{instance_context:.0f}%",
                        "tone": "warning" if instance_context > context_warn_percent else "success",
                    })
                else:
                    row.append(_text("空闲", "caption", "muted"))
                visible_instances.append({"kind": "box", "key": f"panel-instance-{key}", "gap": "xs",
                                          "surface": "inset", "radius": "sm", "padding": "xs", "children": row})
            card.extend(visible_instances)
        elif session_id and context is not None:
            card.append({
                "kind": "progress", "label": "上下文占用", "value": min(context / 100, 1),
                "value_label": f"{context:.0f}%", "tone": "warning" if warn else "success",
            })
        actions = [
            _button("编辑", "edit_member", payload=payload, icon="pencil", tone="ghost", size="xs"),
            _button("存为模版", "save_member_as_template", payload=payload, icon="copy", tone="ghost", size="xs"),
            _button("移除", "remove_member", payload=payload, icon="trash-2", tone="ghost", size="xs", disabled=busy),
        ]
        card.extend([{"kind": "divider"}, _row(actions, justify="between", gap="xs")])
        children.append({
            "kind": "box", "key": f"panel-member-{member_id}", "surface": "surface", "border": True,
            "radius": "lg", "padding": "sm", "gap": "sm", "children": card,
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
