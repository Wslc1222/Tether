"""群聊 MCP 目录与调用。"""

import json

from store import IMAGE_EXTENSIONS, OPEN_RUNS, execution_member, execution_name, message_text


GROUPS_URI = "agent-group://groups"
GROUP_URI_PREFIX = "agent-group://group/"
MIME_TYPE = "application/json"
GROUP_ID = {"type": "string", "minLength": 1, "description": "群聊 ID"}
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
    _tool("get_group", "查看群聊配置、成员和接力状态。", {
        "group_id": GROUP_ID,
    }, ("group_id",)),
    _tool("read_group_messages", "按需读取群公共消息。支持 after_id 正向翻页、before_id 往前翻页、latest 读取最新几条，以及 sender_name 按发送者过滤。", {
        "group_id": GROUP_ID,
        "after_id": {"type": "integer", "minimum": 0, "default": 0},
        "before_id": {"type": "integer", "minimum": 1},
        "limit": {"type": "integer", "minimum": 1, "maximum": 100, "default": 50},
        "latest": {"type": "boolean", "default": False},
        "current_topic_only": {"type": "boolean", "default": False, "description": "仅查看当前话题"},
        "sender_name": {"type": "string", "minLength": 1},
    }, ("group_id",)),
    _tool("search_group_messages", "按关键词（空格分隔的多词 AND 匹配）和可选发送者检索群聊历史消息，按时间正序返回最新命中结果。", {
        "group_id": GROUP_ID,
        "query": {"type": "string", "minLength": 1, "description": "搜索关键词（不区分大小写，空格分隔多词需同时命中）"},
        "sender_name": {"type": "string", "minLength": 1, "description": "可选，仅搜索该发送者的消息"},
        "limit": {"type": "integer", "minimum": 1, "maximum": 50, "default": 10},
    }, ("group_id", "query")),
    _tool("post_group_message", "发送群公共消息。可用 @成员、@成员-槽位 或 @all 指定接力对象，"
          "并在点名后加 [档位] 指定本轮思考档位，实际档位不超过该成员的最大思考程度。"
          "返回各目标的分派结果。未轮到的任务返回群聊队列中的位置标识。", {
        "group_id": GROUP_ID,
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
    _tool("start_new_topic", "在原群聊中开启新话题，停止当前回复并让成员下次被点名时开启新会话。", {
        "group_id": GROUP_ID,
    }, ("group_id",)),
    _tool("stop_group_relay", "停止群聊接力。省略 run_id 时停止该群全部接力。", {
        "group_id": GROUP_ID,
        "run_id": {"type": "string", "minLength": 1},
    }, ("group_id",)),
    _tool("stop_member", "停止指定成员或槽位的当前轮次和排队项。", {
        "group_id": GROUP_ID,
        "member_name": {"type": "string", "minLength": 1, "description": "显示名或显示名-槽位"},
    }, ("group_id", "member_name")),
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


def call_tool(app, params, reply=None):
    tool = params["tool_name"]
    if tool not in TOOL_NAMES:
        raise KeyError("未找到群聊工具")
    args = params["arguments"]
    store = app.store
    if tool == "list_groups":
        result = {"groups": store.list_groups(args.get("include_archived", False))}
    else:
        group = store.get_group(args["group_id"])
        if group is None:
            raise KeyError("未找到群聊")
        group_id = group["id"]
        if tool == "get_group":
            instances = {}
            for instance in store.list_member_instances(group_id):
                instances.setdefault(instance["member_id"], []).append(instance)
            members = []
            for member in store.list_members(group_id):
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
                queued_count = len(app.orchestrator.queued_for_member(group_id, member_id))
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
                "relay_runs": store.list_runs(group_id, OPEN_RUNS),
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
                after_id=max(cursor, group["topic_start_msg_id"] - 1) if args.get("current_topic_only") else cursor,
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
                args["query"],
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
            caller = params["caller"]
            member = store.member_for_session(caller)
            instance_slot = None
            if member and member["group_id"] == group_id:
                instance_slot = member.get("instance_slot")
                sender_type, sender_id, sender_name = "member", member["id"], execution_name(member, instance_slot)
            elif caller in app.brains and caller not in app.runners:
                sender_type, sender_id, sender_name = "brain", caller, app.brains[caller]
            else:
                if store.session_in_previous_topic(group_id, caller, group["topic_start_msg_id"]):
                    raise ValueError("原会话已与当前话题解绑，请在群聊中重新点名")
                sender_type, sender_id, sender_name = "member", caller, f"执行器 · {caller}"
            posted = app.orchestrator.post_message(
                group_id, args.get("content", ""), sender_type=sender_type, sender_id=sender_id,
                sender_name=sender_name, reply_to_msg_id=args.get("reply_to_msg_id"), instance_slot=instance_slot,
                images=args.get("images"), delivery_mode=args.get("delivery_mode", "queue"),
                on_dispatched=(lambda message: reply(_post_result(message))) if reply is not None else None,
            )
            return None if reply is not None else _post_result(posted)
        elif tool == "stop_member":
            name = args["member_name"].strip().casefold()
            targets = {}
            for member in store.list_members(group_id):
                targets[member["display_name"].casefold()] = member, None
                if member["max_concurrency"] > 1:
                    for slot in range(1, member["max_concurrency"] + 1):
                        targets[execution_name(member, slot).casefold()] = member, slot
            if name not in targets:
                raise KeyError("在群聊中未找到该成员或槽位")
            member, slot = targets[name]
            app.orchestrator.stop_member(group_id, member["id"], slot)
            result = {"stopped": True, "target": execution_name(member, slot)}
        elif tool == "start_new_topic":
            result = app.orchestrator.start_new_topic(group_id)
            app.reset_topic_view(group_id)
        else:
            run_id = args.get("run_id")
            if run_id:
                run = store.get_run(run_id)
                if run is None or run["group_id"] != group_id:
                    raise KeyError("在群聊中未找到该接力")
            result = {"stopped": app.orchestrator.stop(group_id, run_id)}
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
