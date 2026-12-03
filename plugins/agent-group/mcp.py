"""群聊 MCP 目录与调用。"""

import json

from store import IMAGE_EXTENSIONS, OPEN_RUNS, execution_name, message_text


GROUPS_URI = "agent-group://groups"
GROUP_URI_PREFIX = "agent-group://group/"
MIME_TYPE = "application/json"
GROUP_ID = {"type": "string", "minLength": 1, "description": "群聊 ID"}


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
          "并在点名后加 [档位] 指定本轮思考档位。", {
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
    }, ("group_id",)),
    _tool("start_new_topic", "在原群聊中开启新话题，停止当前回复并让成员下次被点名时开启新会话。", {
        "group_id": GROUP_ID,
        "title": {"type": "string", "description": "可选的话题标题"},
    }, ("group_id",)),
    _tool("stop_group_relay", "停止群聊接力。省略 run_id 时停止该群全部接力。", {
        "group_id": GROUP_ID,
        "run_id": {"type": "string", "minLength": 1},
    }, ("group_id",)),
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


def call_tool(app, params):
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
            result = {
                "group": group,
                "members": [
                    {**member, "instances": instances.get(member["id"], [])}
                    if member["max_concurrency"] > 1 else member
                    for member in store.list_members(group_id)
                ],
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
            message = app.orchestrator.post_message(
                group_id, args.get("content", ""), sender_type=sender_type, sender_id=sender_id,
                sender_name=sender_name, reply_to_msg_id=args.get("reply_to_msg_id"), instance_slot=instance_slot,
                images=args.get("images"),
            )
            result = {"message": _public_message(message)}
        elif tool == "start_new_topic":
            result = app.orchestrator.start_new_topic(group_id, args.get("title", ""))
            app.reset_topic_view(group_id)
        else:
            run_id = args.get("run_id")
            if run_id:
                run = store.get_run(run_id)
                if run is None or run["group_id"] != group_id:
                    raise KeyError("在群聊中未找到该接力")
            result = {"stopped": app.orchestrator.stop(group_id, run_id)}
    return {
        "content": [{"type": "text", "text": json.dumps(result, ensure_ascii=False)}],
        "structured_content": result,
    }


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
