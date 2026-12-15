"""群聊 MCP 目录与调用。"""

import json

import ui
from store import (
    IMAGE_EXTENSIONS, MEMBER_CONFIG_FIELDS, MEMBER_PERMISSION_MODES, OPEN_RUNS,
    execution_member, execution_name, message_text,
)


GROUPS_URI = "agent-group://groups"
GROUP_URI_PREFIX = "agent-group://group/"
MIME_TYPE = "application/json"
GROUP_ID = {"type": "string", "minLength": 1, "description": "群聊 ID"}
TOPIC_ID = {"type": "string", "minLength": 1, "description": "话题 ID"}
TOPIC_TITLE = {"type": "string", "minLength": 1, "maxLength": 80, "description": "话题标题"}
TOPIC_WRITES = {"post_group_message", "stop_member", "stop_group_relay"}
HISTORY_TOOLS = {"read_group_messages", "search_group_messages"}
TOPIC_TOOLS = TOPIC_WRITES | HISTORY_TOOLS | {"get_group"}
ALL_TOPICS = {
    "type": "boolean", "default": False,
    "description": "读取全部话题，含已归档话题。与 topic_id 和 current_topic_only=true 互斥。",
}
STATUS_FIELDS = ("status", "status_hint", "running_seconds", "idle_seconds", "queued_count")


def _tool(name, description, properties, required=()):
    return {
        "name": name,
        "description": description,
        "input_schema": {
            "type": "object",
            "properties": properties,
            "required": list(required),
            "additionalProperties": False,
        },
    }


TOOLS = [
    _tool("list_groups", "列出群聊。", {
        "include_archived": {"type": "boolean", "default": False},
    }),
    _tool("list_runners", "列出执行器、模型及各模型支持的思考和速度档位。", {
        "include_unavailable": {"type": "boolean", "default": False},
    }),
    _tool("update_member", "按 member_id 或成员显示名局部更新群成员配置，影响所有话题。"
          "切换执行器或模型会重置该成员的会话。请先用 list_runners 查询可选值。", {
        "group_id": GROUP_ID,
        "member_id": {"type": "string", "minLength": 1},
        "member_name": {"type": "string", "minLength": 1, "description": "当前显示名，不含槽位后缀"},
        "display_name": {"type": "string", "minLength": 1, "maxLength": 32},
        "runner_id": {"type": "string", "minLength": 1},
        "model": {"type": ["string", "null"], "minLength": 1, "description": "null 跟随执行器默认模型"},
        "thinking_level": {"type": ["string", "null"], "minLength": 1, "description": "最大思考程度"},
        "service_tier": {"type": ["string", "null"], "minLength": 1, "description": "null 跟随默认速度"},
        "role_prompt": {"type": "string"},
        "is_lead": {"type": "boolean"},
        "permission_mode": {"enum": list(MEMBER_PERMISSION_MODES)},
        "max_concurrency": {"type": "integer", "minimum": 1, "maximum": 5},
    }, ("group_id",)),
    _tool("get_group", "查看群聊配置、成员和接力状态。", {
        "group_id": GROUP_ID, "topic_id": TOPIC_ID,
    }, ("group_id",)),
    _tool("read_group_messages", "按需读取群公共消息。支持 after_id 正向翻页、before_id 往前翻页、latest 读取最新几条，以及 sender_name 按发送者过滤。", {
        "group_id": GROUP_ID, "topic_id": TOPIC_ID, "all_topics": ALL_TOPICS,
        "after_id": {"type": "integer", "minimum": 0, "default": 0},
        "before_id": {"type": "integer", "minimum": 1},
        "limit": {"type": "integer", "minimum": 1, "maximum": 100, "default": 50},
        "latest": {"type": "boolean", "default": False},
        "current_topic_only": {"type": "boolean", "default": False, "description": "仅查看当前话题"},
        "sender_name": {"type": "string", "minLength": 1},
    }, ("group_id",)),
    _tool("search_group_messages", "按关键词（空格分隔的多词 AND 匹配）和可选发送者检索群聊历史消息，按时间正序返回最新命中结果。", {
        "group_id": GROUP_ID, "topic_id": TOPIC_ID, "all_topics": ALL_TOPICS,
        "query": {"type": "string", "minLength": 1, "description": "搜索关键词（不区分大小写，空格分隔多词需同时命中）"},
        "sender_name": {"type": "string", "minLength": 1, "description": "可选，仅搜索该发送者的消息"},
        "limit": {"type": "integer", "minimum": 1, "maximum": 50, "default": 10},
    }, ("group_id", "query")),
    _tool("post_group_message", "发送群公共消息。可用 @成员、@成员-槽位 或 @all 指定接力对象，"
          "并在点名后加 [档位] 指定本轮思考档位，实际档位不超过该成员的最大思考程度。"
          "返回各目标的分派结果。未轮到的任务返回群聊队列中的位置标识。", {
        "group_id": GROUP_ID, "topic_id": TOPIC_ID,
        "content": {"type": "string", "description": "消息正文，可与图片一起发送"},
        "images": {
            "type": "array", "maxItems": 6,
            "description": "内嵌图片。转发群里已有的图片时使用 reply_to_msg_id 引用对应消息。",
            "items": {
                "type": "object", "additionalProperties": False,
                "required": ["media_type", "data_base64"],
                "properties": {
                    "media_type": {"enum": list(IMAGE_EXTENSIONS)},
                    "data_base64": {"type": "string", "minLength": 1},
                    "filename": {"type": "string"},
                    "width": {"type": "integer", "minimum": 1},
                    "height": {"type": "integer", "minimum": 1},
                },
            },
        },
        "reply_to_msg_id": {"type": "integer", "minimum": 1},
        "delivery_mode": {"type": "string", "enum": ["queue", "steer"], "default": "queue",
                          "description": "成员忙碌时排队或插话"},
    }, ("group_id",)),
    _tool("start_new_topic", "在群聊中开启并行话题，其他话题继续运行。", {
        "group_id": GROUP_ID,
    }, ("group_id",)),
    _tool("stop_group_relay", "停止话题内的接力。省略 run_id 时停止该话题全部接力。", {
        "group_id": GROUP_ID, "topic_id": TOPIC_ID,
        "run_id": {"type": "string", "minLength": 1},
    }, ("group_id",)),
    _tool("stop_member", "停止指定成员或槽位的当前轮次和排队项。", {
        "group_id": GROUP_ID, "topic_id": TOPIC_ID,
        "member_name": {"type": "string", "minLength": 1, "description": "显示名或显示名-槽位"},
    }, ("group_id", "member_name")),
    _tool("list_topics", "列出群聊中进行中和已归档的话题。", {
        "group_id": GROUP_ID,
    }, ("group_id",)),
    _tool("create_topic", "创建并行话题，可指定标题。", {
        "group_id": GROUP_ID, "title": TOPIC_TITLE,
    }, ("group_id",)),
    _tool("archive_topic", "停止并归档指定话题，保留历史和成员会话。空话题直接删除，不进入归档。", {
        "group_id": GROUP_ID, "topic_id": TOPIC_ID,
    }, ("group_id", "topic_id")),
    _tool("reopen_topic", "恢复指定话题以继续协作。", {
        "group_id": GROUP_ID, "topic_id": TOPIC_ID,
    }, ("group_id", "topic_id")),
]
TOOL_NAMES = {tool["name"] for tool in TOOLS}


def _public_message(message):
    return {**message, "content": message_text(message)}


def register_tools(app):
    def registered(ok, _result, error):
        if not ok:
            app.log("warning", error.get("message", "注册群聊 MCP 工具失败"))

    app.rpc("mcp.register_tools", {"tools": TOOLS}, registered)


def register_resources(app):
    resources = [{"uri": GROUPS_URI, "name": "群聊列表", "mime_type": MIME_TYPE}]
    resources.extend({
        "uri": f"{GROUP_URI_PREFIX}{group['id']}/summary",
        "name": f"{group['name']} 的交接摘要",
        "mime_type": MIME_TYPE,
    } for group in app.store.list_groups())
    app.rpc("mcp.register_resources", {"resources": resources})


def _tool_result(result):
    return {
        "content": [{"type": "text", "text": json.dumps(result, ensure_ascii=False)}],
        "structured_content": result,
    }


def _post_result(posted):
    return _tool_result({
        "message": _public_message({key: value for key, value in posted.items() if key != "dispatches"}),
        "dispatches": posted["dispatches"],
    })


def _live_status(orchestrator, execution):
    state = orchestrator.member_state(execution, live=True)
    return {field: state[field] for field in STATUS_FIELDS}


def _resolve_topic(store, group, tool, args, caller_topic, *, is_bot):
    group_id = group["id"]
    if tool in HISTORY_TOOLS and args.get("all_topics"):
        if "topic_id" in args or args.get("current_topic_only"):
            raise ValueError("all_topics=true 不能与 topic_id 或 current_topic_only=true 同时使用")
        return None
    if "topic_id" in args:
        topic_id = args["topic_id"]
        topic = store.get_topic(topic_id)
        if topic is None or topic["group_id"] != group_id:
            raise ValueError("未找到群聊话题")
        return topic_id
    if tool == "stop_group_relay" and (run_id := args.get("run_id")):
        run = store.get_run(run_id)
        if run is None or run["group_id"] != group_id:
            raise KeyError("在群聊中未找到该接力")
        return run["topic_id"]
    if tool == "post_group_message" and (reply_id := args.get("reply_to_msg_id")) is not None:
        message = store.get_message(reply_id)
        if message is None or message["group_id"] != group_id:
            raise ValueError("引用的消息不在当前群聊中")
        return message["topic_id"]
    active = store.list_topics(group_id, status="active")
    if len(active) == 1 and tool == "read_group_messages" and not args.get("current_topic_only"):
        return None
    if caller_topic:
        return caller_topic
    if is_bot and tool not in TOPIC_WRITES:
        if tool in HISTORY_TOOLS and not args.get("current_topic_only"):
            return None
        return group["active_topic_id"]
    if len(active) > 1:
        hint = "，或传入 all_topics=true 读取全群历史" if tool in HISTORY_TOOLS else "（可通过 list_topics 查询）"
        raise ValueError(f"当前群聊存在多个并行话题，请显式传入 topic_id{hint}")
    return group["active_topic_id"]


def _runner_info(runner):
    info = {key: runner.get(key) for key in (
        "id", "display_name", "available", "default_model", "default_thinking_level", "default_service_tier",
    )}
    for key in ("detected_models", "thinking_levels", "service_tiers"):
        info[key] = runner.get(key, [])
    for key in ("model_thinking_levels", "model_service_tiers", "model_default_service_tiers"):
        info[key] = runner.get(key, {})
    info["models"] = [{
        "id": model,
        "is_default": model == info["default_model"],
        "thinking_levels": list(ui.member_thinking_levels(runner, model)),
        "default_thinking_level": ui.member_max_thinking_level(runner, model, None),
        "service_tiers": list(ui.member_service_tiers(runner, model)),
        "default_service_tier": ui.member_default_service_tier(runner, model),
    } for model in info["detected_models"]]
    return info


def _update_member(app, group, args):
    if group["archived"]:
        raise ValueError("已归档群聊不能修改成员配置")
    member_id = args.get("member_id")
    name = args.get("member_name", "").casefold()
    if not member_id and not name:
        raise ValueError("请指定 member_id 或 member_name")
    members = app.store.list_members(group["id"])
    by_id = next((member for member in members if member["id"] == member_id), None)
    by_name = next((member for member in members if member["display_name"].casefold() == name), None)
    if (member_id and not by_id) or (name and not by_name):
        raise KeyError("在群聊中未找到该成员")
    if by_id and by_name and by_id is not by_name:
        raise ValueError("member_id 与 member_name 必须指向同一成员")
    patch = {key: args[key] for key in args.keys() & (MEMBER_CONFIG_FIELDS | {"display_name"})}
    if not patch:
        raise ValueError("请至少指定一个要修改的成员字段")
    if "max_concurrency" in patch:
        # JSON Schema integer 也接受 2.0 这样的整数值。
        patch["max_concurrency"] = int(patch["max_concurrency"])
    return app.apply_member_changes(group["id"], by_id or by_name, patch, strict_idle=True)


def call_tool(app, params, reply=None):
    tool = params["tool_name"]
    if tool not in TOOL_NAMES:
        raise KeyError("未找到群聊工具")
    args = params["arguments"]
    store = app.store
    if tool == "list_runners":
        result = {"runners": [
            _runner_info(runner) for runner in app.runners.values()
            if runner["available"] or args.get("include_unavailable")
        ]}
    elif tool == "list_groups":
        result = {"groups": store.list_groups(args.get("include_archived", False))}
    else:
        group = store.get_group(args["group_id"])
        if group is None:
            raise KeyError("未找到群聊")
        if tool == "update_member":
            return _tool_result(_update_member(app, group, args))
        group_id = group["id"]
        caller = params.get("caller")
        is_bot = caller in app.bots and caller not in app.runners
        member = store.member_for_session(caller)
        caller_topic = member["topic_id"] if member and member["group_id"] == group_id else None
        topic_id = group["topic_id"]
        if tool in TOPIC_TOOLS or tool in {"archive_topic", "reopen_topic"}:
            topic_id = _resolve_topic(store, group, tool, args, caller_topic, is_bot=is_bot)
        if topic_id and topic_id != group["topic_id"]:
            group = store.get_group(group_id, topic_id)
        if tool == "list_topics":
            result = {"topics": store.list_topics(group_id), "active_topic_id": group["active_topic_id"]}
        elif tool in {"create_topic", "start_new_topic"}:
            result = app.orchestrator.start_new_topic(group_id, args.get("title"))
            if app.group_id == group_id:
                app.select_group(group_id, result["topic_id"])
        elif tool in {"archive_topic", "reopen_topic"}:
            if tool == "archive_topic":
                topic = app.orchestrator.archive_topic(group_id, topic_id)
            else:
                topic = store.reopen_topic(group_id, topic_id)
                if app.group_id == group_id:
                    app.select_group(group_id)
                app.group_changed(group_id)
            result = {"topic": topic, "active_topic_id": store.get_group(group_id)["active_topic_id"]}
        elif tool == "get_group":
            instances = {}
            for instance in store.list_member_instances(group_id, topic_id=topic_id):
                instances.setdefault(instance["member_id"], []).append(instance)
            members = []
            for member in store.list_members(group_id, topic_id=topic_id):
                member_id = member["id"]
                if member["max_concurrency"] == 1:
                    members.append({**member, **_live_status(app.orchestrator, member)})
                    continue
                slots = [
                    {**instance, **_live_status(app.orchestrator, execution_member(member, instance))}
                    for instance in instances.get(member_id, ())
                ]
                priority = {"idle": 0, "queued": 1, "running": 2, "waiting": 3}
                state = max(slots, key=lambda item: priority[item["status"]], default={"status": "idle", "status_hint": None})
                queued_count = len(app.orchestrator.queued_for_member(group_id, member_id, topic_id=topic_id))
                status, hint = state["status"], state["status_hint"]
                if queued_count and status == "idle":
                    status, hint = "queued", "排队中"
                members.append({
                    **member, "instances": slots, "status": status, "status_hint": hint,
                    "running_seconds": max((item["running_seconds"] for item in slots), default=0),
                    "idle_seconds": min((item["idle_seconds"] for item in slots if item["session_id"]), default=0)
                    if status == "idle" else 0,
                    "queued_count": queued_count,
                })
            result = {
                "group": group,
                "members": members,
                "topic": store.get_topic(topic_id),
                "relay_runs": store.list_runs(group_id, OPEN_RUNS, topic_id=topic_id),
            }
        elif tool == "read_group_messages":
            cursor = int(args.get("after_id", 0))
            before_id = args.get("before_id")
            if before_id is not None:
                before_id = int(before_id)
            limit = int(args.get("limit", 50))
            latest = bool(args.get("latest", False))
            sender_name = args.get("sender_name")
            page = store.list_messages(
                group_id,
                after_id=cursor,
                topic_id=topic_id,
                before_id=before_id,
                limit=limit + 1,
                latest=latest,
                sender_name=sender_name,
                include_streaming=False,
            )
            has_extra = len(page) > limit
            window = page[-limit:] if latest and has_extra else page[:limit]
            messages = []
            # MCP 帧同时包含文本与结构化数据，提前留出 NDJSON 编码开销。
            remaining_bytes = 350_000
            if latest:
                for message in reversed(window):
                    message = _public_message(message)
                    size = len(json.dumps(message, ensure_ascii=False).encode("utf-8"))
                    if size > remaining_bytes and messages:
                        break
                    messages.append(message)
                    remaining_bytes -= size
                messages.reverse()
            else:
                for message in window:
                    message = _public_message(message)
                    size = len(json.dumps(message, ensure_ascii=False).encode("utf-8"))
                    if size > remaining_bytes and messages:
                        break
                    messages.append(message)
                    remaining_bytes -= size
            result = {
                "messages": messages,
                "first_id": messages[0]["id"] if messages else None,
                "next_after_id": messages[-1]["id"] if messages else cursor,
                "has_more": has_extra or len(window) > len(messages),
            }
        elif tool == "search_group_messages":
            limit = int(args.get("limit", 10))
            matched, total_matches = store.search_messages(
                group_id,
                args["query"], topic_id=topic_id,
                sender_name=args.get("sender_name"),
                limit=limit,
            )
            messages = []
            remaining_bytes = 350_000
            for message in reversed(matched):
                message = _public_message(message)
                size = len(json.dumps(message, ensure_ascii=False).encode("utf-8"))
                if size > remaining_bytes and messages:
                    break
                messages.append(message)
                remaining_bytes -= size
            messages.reverse()
            result = {
                "messages": messages,
                "total_matches": total_matches,
                "truncated": total_matches > len(messages),
            }
        elif tool == "post_group_message":
            instance_slot = None
            if caller_topic == topic_id:
                instance_slot = member.get("instance_slot")
                sender_type, sender_id, sender_name = "member", member["id"], execution_name(member, instance_slot)
            elif is_bot:
                sender_type, sender_id, sender_name = "bot", caller, app.bots[caller]
            else:
                sender_type, sender_id, sender_name = "member", caller, f"执行器 · {caller}"
            posted = app.orchestrator.post_message(
                group_id, args.get("content", ""), sender_type=sender_type, sender_id=sender_id,
                sender_name=sender_name, reply_to_msg_id=args.get("reply_to_msg_id"), instance_slot=instance_slot,
                topic_id=topic_id, images=args.get("images"), delivery_mode=args.get("delivery_mode", "queue"),
                on_dispatched=(lambda message: reply(_post_result(message))) if reply is not None else None,
            )
            return None if reply is not None else _post_result(posted)
        elif tool == "stop_member":
            name = args["member_name"].strip().casefold()
            targets = {}
            for member in store.list_members(group_id, topic_id=topic_id):
                targets[member["display_name"].casefold()] = member, None
                if member["max_concurrency"] > 1:
                    for slot in range(1, member["max_concurrency"] + 1):
                        targets[execution_name(member, slot).casefold()] = member, slot
            if name not in targets:
                raise KeyError("在群聊中未找到该成员或槽位")
            member, slot = targets[name]
            app.orchestrator.stop_member(group_id, member["id"], slot, topic_id=topic_id)
            result = {"stopped": True, "target": execution_name(member, slot)}
        else:
            run_id = args.get("run_id")
            if run_id:
                run = store.get_run(run_id)
                if run is None or run["topic_id"] != topic_id:
                    raise KeyError("在群聊中未找到该接力")
            result = {"stopped": app.orchestrator.stop(group_id, run_id, topic_id=topic_id)}
    return _tool_result(result)


def read_resource(app, params):
    uri = params["uri"]
    if uri == GROUPS_URI:
        result = {"groups": app.store.list_groups()}
    elif uri.startswith(GROUP_URI_PREFIX) and uri.endswith("/summary"):
        group_id = uri[len(GROUP_URI_PREFIX):-len("/summary")]
        group = app.store.get_group(group_id)
        if not group or group["archived"]:
            raise KeyError("未找到群聊摘要")
        result = {key: group[key] for key in ("id", "name", "summary", "summary_until_msg_id")}
    else:
        raise KeyError("未找到群聊资源")
    return {"contents": [{
        "uri": uri, "mime_type": MIME_TYPE, "text": json.dumps(result, ensure_ascii=False),
    }]}
