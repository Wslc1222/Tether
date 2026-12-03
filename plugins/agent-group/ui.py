"""群聊的 GPUI 声明式界面，由 Tether 宿主渲染。"""

from datetime import datetime

from store import execution_key, execution_name
from zlib import crc32


COMPOSER_KEY = "composer_input"
DEFAULT_OPTION = "__runner_default__"
IDENTITY_TONES = ("info", "accent", "success", "brain")


def _text(value, style=None, tone=None, **props):
    node = {"kind": "text", "value": value, **props}
    if style:
        node["style"] = style
    if tone:
        node["tone"] = tone
    return node


def _button(label, action_id, *, payload=None, **props):
    node = {"kind": "button", "label": label, "action_id": action_id, **props}
    if payload is not None:
        node["payload"] = payload
    return node


def _row(children, **props):
    return {"kind": "row", "gap": "sm", "align": "center", "children": children, **props}


def _preview(content, limit=100):
    line = " ".join(content.split())
    return line if len(line) <= limit else f"{line[:limit - 1]}…"


def _member_tone(member, sender_type="member"):
    if sender_type == "brain":
        return "brain"
    if member.get("is_lead"):
        return "accent"
    if member.get("runner_id") == "codex" or member.get("can_edit_files"):
        return "success"
    return IDENTITY_TONES[member.get("sort_order", 0) % len(IDENTITY_TONES)]


def build_left_sidebar(groups, workspaces, selected_group_id, active_group_ids):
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
                _button("新建", "new_group", icon="plus", tone="ghost", size="xs"),
            ], key="sidebar-header", justify="between", wrap=False),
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
            {"kind": "badge", "label": message["content"], "tone": "muted", "icon": "rotate-cw"},
            {"kind": "box", "grow": True, "children": [{"kind": "divider"}]},
        ], key=key, align="center", gap="sm", wrap=False)

    created_at = datetime.fromtimestamp(message["created_at_ms"] / 1000)
    timestamp = _text(created_at.strftime("%H:%M"), "caption", "muted", truncate=True)
    reply_button = _button(
        "引用", "reply", payload={**group_payload, "msg_id": message_id}, tone="ghost", size="xs",
    )
    body = []
    quoted_id = message["reply_to_msg_id"]
    if quoted_id and show_quote:
        quote = f"消息 #{quoted_id}"
        if reply_to:
            quote = _preview(reply_to["content"])
            if reply_to["sender_type"] != "user":
                quote = f'{reply_to["sender_name"]} · {quote}'
        body.append({
            "kind": "box", "surface": "inset", "accent_bar": True, "tone": "accent",
            "fit_content": True, "max_width": 560,
            "padding": "xs", "radius": "sm",
            "children": [_text(quote, "caption", "muted", truncate=True)],
        })

    if sender_type == "user":
        return {
            "kind": "column", "key": key, "gap": "xs", "children": [
                _row([{
                    "kind": "box", "surface": "primary", "fit_content": True, "max_width": 520,
                    "radius": "lg", "padding": "sm", "gap": "xs",
                    "children": [*body, _text(message["content"], tone="on_primary", key=f"{key}-body")],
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
        metadata.append({"kind": "badge", "label": "云端大脑 · MCP", "tone": "brain"})
    elif member.get("is_lead"):
        metadata.append({"kind": "badge", "label": "Lead", "tone": "accent"})
    if model:
        metadata.append(_text(model, "mono", "muted", truncate=True))
    if sender_type == "member" and (thinking_level := message.get("thinking_level")):
        metadata.append({"kind": "badge", "label": thinking_level, "tone": "muted"})

    status = message["status"]
    tool_hint = message["tool_hint"]
    header_actions = []
    if status == "streaming":
        waiting = member_state.get("status") == "waiting"
        metadata.append({
            "kind": "badge", "label": (member_state.get("status_hint") or "待审批") if waiting else "生成中",
            "tone": "warning" if waiting else "info", "dot": True,
        })
        if sender_type == "member" and message.get("sender_id"):
            payload = {**group_payload, "member_id": message["sender_id"]}
            if message.get("instance_slot") is not None:
                payload["instance_slot"] = message["instance_slot"]
            header_actions.append(_button(
                "停止", "stop_member", payload=payload,
                icon="square", tone="ghost", size="xs",
            ))
        if tool_hint:
            body.append(_text(f"› {_preview(tool_hint)}", "caption", "muted", truncate=True))
    if message["content"]:
        body.append({"kind": "markdown", "key": f"{key}-body", "content": message["content"]})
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
            _row([_row(metadata, gap="xs", grow=True), *header_actions], justify="between", gap="xs", wrap=False),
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
        original_session = "原会话"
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
        original_session = "原会话" if buttons else "前往原会话回答"
    buttons.append(_button(
        original_session, "open_session", payload={"session_id": session_id},
        icon="external-link", tone="ghost", size="xs",
    ))
    return {
        "kind": "box", "key": key, "surface": "warning", "border": True, "tone": "warning",
        "padding": "sm", "radius": "lg", "gap": "xs",
        "children": [*children, _row(buttons, gap="xs")],
    }


def build_main_view(
    group, members=(), messages=(), *, workspace_name="", member_states=None,
    controls=(), composer_revision=0, reply_to=None, active=False,
    referenced_messages=None, adjacent_replies=(), has_earlier=False, has_later=False, active_control_index=0,
    executions=None, can_start_topic=False,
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
        "新话题", "new_topic", payload=group_payload, icon="rotate-cw", tone="ghost", size="xs",
        disabled=not can_start_topic,
    )]
    if active or active_count:
        overview.append({"kind": "dot", "tone": "info", "size": 6})
        if active_count >= 2:
            overview.append(_text(f"{active_count} 位并发中", "caption", "info", truncate=True))
        header_right.append(_button(
            "全部停止" if active_count >= 2 else "停止", "stop_group", payload=group_payload,
            icon="square", tone="danger", size="xs",
        ))
    header_right.append({
        "kind": "box", "key": "member-overview", "direction": "row",
        "align": "center", "gap": "xs", "surface": "inset", "radius": "full", "padding": "xs",
        "action_id": "toggle_right_panel", "payload": group_payload, "right_panel_trigger": True,
        "children": overview,
    })
    header = {
        "kind": "box", "key": "group-header", "direction": "row", "align": "center",
        "justify": "between", "padding": "sm", "gap": "sm", "min_height": 44, "wrap": False,
        "children": [header_left, _row(header_right, gap="xs", wrap=False)],
    }

    references = dict(referenced_messages or {})
    references.update({message["id"]: message for message in messages})
    message_cards = []
    if has_earlier:
        message_cards.append(_button(
            "加载更早的消息", "load_earlier", payload=group_payload, tone="ghost", size="xs",
        ))
    previous_is_ai = False
    previous_date = None
    today = datetime.now().date()
    for message in messages:
        sender_type = message["sender_type"]
        is_ai = sender_type in {"member", "brain"}
        message_date = datetime.fromtimestamp(message["created_at_ms"] / 1000).date()
        if message_date != previous_date:
            days_ago = (today - message_date).days
            label = {0: "今天", 1: "昨天"}.get(days_ago, f"{message_date.month}月{message_date.day}日")
            message_cards.append(_row([
                {"kind": "badge", "label": label, "tone": "muted"},
            ], key=f"date-{message_date.isoformat()}", justify="center"))
        elif is_ai and previous_is_ai:
            message_cards.append({"kind": "divider", "key": f'msg-divider-{message["id"]}'})
        sender_id = message["sender_id"] if sender_type == "member" else None
        message_cards.append(build_message_card(
            message,
            members_by_id.get(sender_id),
            references.get(message["reply_to_msg_id"]),
            member_states.get(execution_key(sender_id, message.get("instance_slot"))),
            show_quote=message["id"] not in adjacent_replies,
        ))
        previous_is_ai = is_ai
        previous_date = message_date
    if has_later:
        message_cards.append(_button(
            "返回最新消息", "load_latest", payload=group_payload, tone="ghost", size="xs",
        ))
    empty = not message_cards
    if empty:
        guidance = _text("发送消息，或 @成员 发起协作。", "caption", "muted", align="center") if members else _button(
            "添加成员", "add_member", payload=group_payload, icon="plus", tone="primary", size="xs",
            right_panel_trigger=True,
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
                    _button("切换查看", "next_control", payload=group_payload, tone="ghost", size="xs"),
                ],
            })

    if active_count >= 2:
        activity = [_text("并发中", "caption", "muted")]
        for member, state in active_members:
            waiting = state["status"] == "waiting"
            hint = state.get("status_hint") or ("待审批" if waiting else "生成中")
            slot = member.get("instance_slot")
            payload = {**group_payload, "member_id": member["id"]}
            if slot is not None:
                payload["instance_slot"] = slot
            activity.append({
                "kind": "box", "key": f'concurrent-{execution_key(member["id"], slot)}',
                "direction": "row", "align": "center",
                "surface": "warning" if waiting else "inset", "border": True,
                **({"tone": "warning"} if waiting else {}),
                "radius": "full", "padding": "xs", "gap": "xs",
                "children": [
                    {"kind": "dot", "tone": _member_tone(member), "size": 6},
                    _text(f'{execution_name(member, slot)} · {hint}', "caption", truncate=True),
                    _button("停止", "stop_member", payload=payload,
                            icon="close", tone="ghost", size="xs"),
                ],
            })
        composer_stack.append(_row(activity, key="concurrent-runners", gap="xs", wrap=True))

    composer_children = []
    if reply_to:
        preview = _preview(reply_to["content"])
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
    elif lead and not reply_to:
        placeholder = f'发给 {lead["display_name"]}，输入 @ 提及成员…'
    else:
        placeholder = "输入消息或 @ 提及成员…" if members else "输入消息…"
    textarea = {
        "kind": "textarea", "key": COMPOSER_KEY, "value": "", "action_id": "send",
        "placeholder": placeholder, "borderless": True, "rows": 1, "max_rows": 6,
        "submit_on_enter": True, "emit_on_change": False, "revision": composer_revision,
    }
    if members:
        items = []
        for member in members:
            model = member_states.get(member["id"], {}).get("model") or member.get("model")
            item = {"value": member["display_name"], "label": member["display_name"], "tone": _member_tone(member)}
            details = [model] if model else []
            maximum = member.get("max_concurrency", 1)
            if maximum > 1:
                details.append(f"最多 {maximum} 个并发实例")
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

    composer_children.append(_row([
        {"kind": "box", "grow": True, "children": [textarea]},
        {"kind": "box", "children": [
            _button("发送", "send", key="composer-send", payload=group_payload, icon="arrow-up",
                    tone="primary", size="sm", include_input_keys=[COMPOSER_KEY]),
        ]},
    ], key="composer-actions", align="center", gap="xs", wrap=False))
    composer_stack.append({
        "kind": "box", "key": "group-composer", "surface": "surface", "border": True,
        "radius": "lg", "padding": "sm", "gap": "xs", "children": composer_children,
    })

    return {
        **root,
        "children": [
            header,
            {"kind": "divider"},
            chat_scroll,
            {
                "kind": "box", "key": "composer-dock", "align": "center", "padding": "sm",
                "children": [{
                    "kind": "box", "key": "composer-stack", "max_width": 720,
                    "gap": "sm", "children": composer_stack,
                }],
            },
        ],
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


def member_thinking_levels(runner, model):
    return runner.get("model_thinking_levels", {}).get(
        model or runner.get("default_model"), runner.get("thinking_levels", ()),
    )


def member_default_thinking_level(runner, model):
    level = runner.get("default_thinking_level")
    return level if level in member_thinking_levels(runner, model) else None


def _field(label, control):
    return {
        "kind": "column", "gap": "xs",
        "children": [_text(label, "label"), control],
    }


def _build_member_form(group, form, runners, revision, member, state):
    member_id = form.get("id")
    runner_id = form.get("runner_id")
    runner = runners.get(runner_id, {})
    available = bool(runner.get("available"))
    same_config = member and all(form[key] == member[key] for key in ("runner_id", "model", "thinking_level"))
    model = form.get("model")
    models = list(runner.get("detected_models", ()))
    if model and model not in models:
        models.append(model)
    runner_options = [
        {"value": candidate["id"], "label": candidate["display_name"]}
        for candidate in runners.values() if candidate["available"] or candidate["id"] == runner_id
    ]
    if runner_id and not runner:
        runner_options.append({"value": runner_id, "label": f"{runner_id}（不可用）"})
    runner_control = {
        "kind": "segmented" if 0 < len(runner_options) <= 3 else "select",
        "key": "mf_runner", "action_id": "mf_runner",
        "options": runner_options, "selected": runner_id,
    }
    if runner_control["kind"] == "segmented":
        runner_control["full_width"] = True
    else:
        runner_control["placeholder"] = "暂无可用执行器"
    payload = {"group_id": group["id"]}
    if member_id:
        payload["member_id"] = member_id
    fields = [_row([
        _text("编辑成员" if member_id else "添加群成员", "title"),
        _button("返回", "cancel_member_form", payload=payload, icon="arrow-left",
                tone="ghost", size="xs"),
    ], justify="between", wrap=False)]
    # Input 用 action_id 切换编辑对象，普通重渲染继续保留宿主输入缓存。
    fields.append(_field("显示名", {
        "kind": "input", "key": "mf_display_name", "label": "显示名",
        "placeholder": "如：规划者、执行者",
        "value": form.get("display_name", ""),
        "action_id": f"mf_text_{revision}",
    }))
    fields.append(_field("执行器", runner_control))
    if not available:
        note = "当前执行器不可用" if runner_id else "请先配置可用的执行器"
        fields.append(_text(note, "caption", "warning"))
    thinking_level = form.get("thinking_level")
    levels = list(member_thinking_levels(runner, model))
    if thinking_level and thinking_level not in levels:
        levels.append(thinking_level)
    for key, label, value, choices in (
        ("mf_model", "模型", model, models),
        ("mf_thinking_level", "思考档位", thinking_level, levels),
    ):
        fields.append(_field(label, {
            "kind": "select", "key": key, "action_id": key,
            "selected": value or DEFAULT_OPTION,
            "options": [
                {"value": DEFAULT_OPTION, "label": "使用默认值"},
                *({"value": item, "label": item} for item in choices),
            ] if runner_id else [],
        }))
    fields.extend([
        {"kind": "textarea", "key": "mf_role_prompt", "action_id": "mf_role_prompt",
         "label": "角色说明", "value": form.get("role_prompt", ""), "rows": 3, "max_rows": 5,
         "emit_on_change": False, "revision": revision},
        {"kind": "switch", "key": "mf_is_lead", "action_id": "mf_is_lead",
         "label": "设为群 Lead", "checked": bool(form.get("is_lead"))},
        {"kind": "switch", "key": "mf_can_edit_files", "action_id": "mf_can_edit_files",
         "label": "允许修改工作区文件", "checked": bool(form.get("can_edit_files"))},
        _text("实际文件权限仍由执行器设置决定。", "caption", "muted"),
        {"kind": "switch", "key": "mf_allow_multi", "action_id": "mf_allow_multi",
         "label": "允许并发多开", "checked": form.get("max_concurrency", 1) > 1},
    ])
    if form.get("max_concurrency", 1) > 1:
        fields.extend([
            _field("并发上限", {
                "kind": "segmented", "key": "mf_max_concurrency", "action_id": "mf_max_concurrency",
                "options": [{"value": str(limit), "label": str(limit)} for limit in range(2, 6)],
                "selected": str(form["max_concurrency"]), "full_width": True,
            }),
            _text("每个槽位有独立会话，可用 @成员-2 指定槽位。", "caption", "muted"),
        ])
    if member and member["session_id"]:
        fields.append(_button(
            "总结并重置会话（释放上下文）", "reset_member", payload=payload,
            tone="ghost", size="xs", full_width=True, disabled=state.get("status") in {"running", "waiting"},
        ))
    fields.extend([
        {"kind": "divider"},
        _row([
            _button("取消", "cancel_member_form", payload=payload, tone="ghost"),
            _button("保存", "save_member", payload=payload, tone="primary",
                    include_input_keys=["mf_display_name", "mf_role_prompt"],
                    disabled=bool(form.get("saving")) or not (available or same_config)),
        ], justify="end", wrap=False),
    ])
    return {"kind": "column", "key": "panel-member-form", "gap": "sm", "children": fields}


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
                    _text("滚动摘要", "label"),
                    {"kind": "markdown", "key": "group-summary", "content": summary},
                    _button("清空摘要", "clear_summary", payload=payload, tone="ghost", size="xs"),
                ],
            }] if summary else []),
            _button("保存更改", "save_group_settings", payload=payload, tone="primary", full_width=True,
                    include_input_keys=["gs_name", "gs_desc"]),
            {"kind": "divider"},
            _button("归档此群", "archive_group", payload=payload, tone="danger", size="xs"),
        ],
    }


def build_right_panel(
    group, members=(), *, workspaces=None, runners=None, member_states=None, tab="members",
    member_form=None, group_settings=None, revision=0, token_total=None, context_warn_percent=70, executions=(),
):
    children = []
    panel = {"kind": "column", "key": "right-panel-root", "gap": "md", "children": children}
    if group is None:
        children.append(_text("先在左侧选择一个群聊", "caption", "muted", align="center"))
        return panel

    children.append({
        "kind": "segmented", "key": "panel-tab", "action_id": "switch_panel_tab",
        "options": [
            {"value": "members", "label": f"群成员 ({len(members)})"},
            {"value": "settings", "label": "群设置"},
        ],
        "selected": tab, "full_width": True,
    })
    if tab == "settings":
        children.append(_build_group_settings(group, workspaces or {}, group_settings or {}, revision))
        return panel
    member_states = member_states or {}
    runners = runners or {}
    if member_form is not None:
        member_id = member_form.get("id")
        member = next((item for item in members if item["id"] == member_id), None)
        children.append(_build_member_form(
            group, member_form, runners, revision, member, member_states.get(member_id, {}),
        ))
        return panel

    children.append({
        "kind": "box", "key": "group-token-total", "surface": "inset", "radius": "md", "padding": "sm",
        "gap": "xs", "children": [
            _row([
                _text("本群累计 Token", "label"),
                _text(f"{token_total:,}" if token_total is not None else "暂无数据", "mono", "muted"),
            ], justify="between"),
        ],
    })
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
        heading.append({
            "kind": "badge", "label": "可改文件" if member["can_edit_files"] else "只读", "tone": "muted",
        })
        if maximum > 1:
            heading.append({"kind": "badge", "label": f"多开 ×{maximum}", "tone": "info"})
        runner = runners.get(member["runner_id"], {})
        model = state.get("model") or member["model"] or runner.get("default_model")
        thinking = (member["thinking_level"] or state.get("thinking_level")
                    or member_default_thinking_level(runner, model))
        details = [runner.get("display_name", member["runner_id"]), model or "默认模型"]
        if thinking:
            details.append(thinking)
        card = [_row(heading, gap="xs"), _text(" · ".join(details), "mono", "muted", truncate=True)]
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
            card.extend(visible_instances or [
                _text(f"惰性待命 · 首次被 @ 自动创建会话（最多 {maximum} 个并发实例）", "caption", "muted"),
            ])
        elif not session_id:
            card.append(_text("惰性待命 · 首次被 @ 自动创建会话", "caption", "muted"))
        elif context is None:
            card.append(_text("暂无上下文用量", "caption", "muted"))
        else:
            card.append({
                "kind": "progress", "label": "上下文占用", "value": min(context / 100, 1),
                "value_label": f"{context:.0f}%", "tone": "warning" if warn else "success",
            })
        actions = [
            _button("编辑", "edit_member", payload=payload, tone="ghost", size="xs"),
            _button("移除", "remove_member", payload=payload, tone="ghost", size="xs", disabled=busy),
        ]
        card.extend([{"kind": "divider"}, _row(actions, justify="between", gap="xs")])
        children.append({
            "kind": "box", "key": f"panel-member-{member_id}", "surface": "surface", "border": True,
            "radius": "lg", "padding": "sm", "gap": "sm", "children": card,
        })
    children.append(_button("添加成员", "add_member", payload={"group_id": group["id"]},
                            icon="plus", tone="primary", full_width=True))
    return panel
