"""群聊 MCP 目录与调用。"""

import hashlib
import json
import re
import uuid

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
TOPIC_WRITES = {
    "reset_member", "post_group_message", "stop_member", "stop_group_relay",
    "mark_topic_read", "answer_question", "respond_approval",
}
HISTORY_TOOLS = {"read_group_messages", "search_group_messages"}
TOPIC_TOOLS = TOPIC_WRITES | HISTORY_TOOLS | {"get_group", "request_user_decision"}
ALL_TOPICS = {
    "type": "boolean", "default": False,
    "description": "读取全部话题，含已归档话题。与 topic_id 和 current_topic_only=true 互斥。",
}
STATUS_FIELDS = ("context_percent", "status", "status_hint", "running_seconds", "idle_seconds", "queued_count")
MAX_PENDING_DECISIONS_PER_TOPIC = 3
EVENT_ID_INVALID_CHARS = re.compile(r"[^A-Za-z0-9._:-]")


BOT_ONLY = {
    "list_pending_controls", "list_pending_decisions", "respond_approval", "answer_question",
    "resolve_user_decision", "create_group", "update_group",
    "add_member", "remove_member", "rename_topic", "mark_topic_read",
}
RUNNER_ONLY = {"request_user_decision"}
READ_ONLY = HISTORY_TOOLS | {
    "list_groups", "list_topics", "list_runners", "get_group",
    "list_pending_controls", "list_pending_decisions",
}
IDEMPOTENT = READ_ONLY | {"mark_topic_read", "request_user_decision", "resolve_user_decision"}
OPEN_WORLD = {"post_group_message", "respond_approval"}
DESTRUCTIVE = OPEN_WORLD | {
    "reset_member",
    "update_member", "update_group", "remove_member", "archive_topic", "stop_member", "stop_group_relay",
}
ID = {"type": "string", "minLength": 1}
MEMBER_FIELDS = {
    "display_name": {"type": "string", "minLength": 1, "maxLength": 32},
    "runner_id": {"type": "string", "minLength": 1},
    "model": {"type": ["string", "null"], "minLength": 1, "description": "null 跟随执行器默认模型"},
    "thinking_level": {"type": ["string", "null"], "minLength": 1, "description": "最大思考程度"},
    "service_tier": {"type": ["string", "null"], "minLength": 1, "description": "null 跟随默认速度"},
    "role_prompt": {"type": "string"},
    "is_lead": {"type": "boolean"},
    "permission_mode": {"enum": list(MEMBER_PERMISSION_MODES)},
    "max_concurrency": {"type": "integer", "minimum": 1, "maximum": 5},
}
CONTROL_TARGET = {"group_id": GROUP_ID, "topic_id": TOPIC_ID, "session_id": ID, "member_name": ID}
REQUEST_DECISION_OPTION_SCHEMA = {
    "type": "object",
    "properties": {
        "id": {"type": "string", "minLength": 1, "maxLength": 64},
        "label": {"type": "string", "minLength": 1, "maxLength": 120},
        "description": {"type": "string", "maxLength": 500},
        "recommended": {"type": "boolean"},
    },
    "required": ["id", "label"],
    "additionalProperties": False,
}
DECISION_OPTION_SCHEMA = {
    "type": "object",
    "properties": {
        "id": {"type": "string", "minLength": 1, "maxLength": 64},
        "label": {"type": "string", "minLength": 1, "maxLength": 120},
        "description": {"type": "string", "maxLength": 500},
        "recommended": {"type": "boolean"},
    },
    "required": ["id", "label", "description", "recommended"],
    "additionalProperties": False,
}
EVENTS = [
    {
        "name": "control_required",
        "description": "当群聊成员会话出现新的待审批或待回答控制卡时触发。",
        "targets": ["bots"],
        "input_schema": {
            "type": "object",
            "properties": {
                "group_id": GROUP_ID,
                "topic_id": TOPIC_ID,
                "control_type": {"type": "string", "enum": ["approval", "question"]},
            },
            "additionalProperties": False,
        },
        "payload_schema": {
            "type": "object",
            "properties": {
                "group_id": {"type": "string", "minLength": 1},
                "group_name": {"type": "string"},
                "topic_id": {"type": "string", "minLength": 1},
                "topic_title": {"type": "string"},
                "control_type": {"type": "string", "enum": ["approval", "question"]},
                "control_id": {"type": "string", "minLength": 1},
                "session_id": {"type": "string", "minLength": 1},
                "member_id": {"type": "string", "minLength": 1},
                "member_name": {"type": "string"},
                "title": {"type": "string"},
                "summary": {"type": "string"},
                "options": {
                    "type": "array",
                    "maxItems": 20,
                    "items": {
                        "oneOf": [
                            {"type": "string"},
                            {
                                "type": "object",
                                "properties": {
                                    "id": {"type": "string"},
                                    "label": {"type": "string"},
                                },
                                "required": ["id", "label"],
                                "additionalProperties": False,
                            },
                        ],
                    },
                },
            },
            "required": [
                "group_id", "group_name", "topic_id", "topic_title",
                "control_type", "control_id", "session_id", "member_id",
                "member_name", "title", "summary", "options",
            ],
            "additionalProperties": False,
        },
    },
    {
        "name": "decision_required",
        "description": "当群聊成员遇到需要用户拍板的方案或权衡选择时触发。",
        "targets": ["bots"],
        "input_schema": {
            "type": "object",
            "properties": {
                "group_id": GROUP_ID,
                "topic_id": TOPIC_ID,
            },
            "additionalProperties": False,
        },
        "payload_schema": {
            "type": "object",
            "properties": {
                "decision_id": {"type": "string", "minLength": 1},
                "group_id": {"type": "string", "minLength": 1},
                "group_name": {"type": "string"},
                "topic_id": {"type": "string", "minLength": 1},
                "topic_title": {"type": "string"},
                "requester_name": {"type": "string"},
                "title": {"type": "string", "minLength": 1},
                "summary": {"type": "string"},
                "options": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 6,
                    "items": DECISION_OPTION_SCHEMA,
                },
                "allow_freeform": {"type": "boolean"},
            },
            "required": [
                "decision_id", "group_id", "group_name", "topic_id", "topic_title",
                "requester_name", "title", "summary", "options", "allow_freeform",
            ],
            "additionalProperties": False,
        },
    },
]
EVENT_NAMES = {event["name"] for event in EVENTS}


def _tool(name, description, properties, required=()):
    targets = ["bots"] if name in BOT_ONLY else (["runners"] if name in RUNNER_ONLY else None)
    return {
        "name": name,
        **({"targets": targets} if targets is not None else {}),
        "annotations": {
            "read_only_hint": name in READ_ONLY,
            "destructive_hint": name in DESTRUCTIVE,
            "idempotent_hint": name in IDEMPOTENT,
            "open_world_hint": name in OPEN_WORLD,
        },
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
        "only_unread": {"type": "boolean"},
        "only_attention": {"type": "boolean", "description": "仅含未读、待处理控制卡或停滞的群聊"},
        "only_active": {"type": "boolean", "description": "仅含运行中或排队任务的群聊"},
        "updated_after_ms": {"type": "integer", "description": "仅返回 last_activity_at_ms 大于该值的群聊"},
        "include_archived": {"type": "boolean", "default": False},
    }),
    _tool("list_runners", "列出执行器、模型及各模型支持的思考和速度档位。", {
        "include_unavailable": {"type": "boolean", "default": False},
    }),
    _tool("update_member", "按 member_id 或成员显示名局部更新群成员配置，影响所有话题。"
          "仅 Bot 可修改 is_lead。涉及解绑会话的执行器、模型或并发变更仅限本群 Lead 或 Bot。请先用 list_runners 查询可选值。", {
        "group_id": GROUP_ID,
        "member_id": {"type": "string", "minLength": 1},
        "member_name": {"type": "string", "minLength": 1, "description": "当前显示名，不含槽位后缀"},
        **MEMBER_FIELDS,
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
    _tool("start_new_topic", "在群聊中开启并行话题，其他话题继续运行。推荐使用 create_topic。", {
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
    _tool("reset_member", "仅当前绑定话题的群聊 Lead 或外部 Bot 可调用。即时清空成员全部槽位或指定槽位的会话上下文，"
          "下次派单新建会话，保留原会话记录，不改写话题交接摘要。目标忙碌时整批拒绝。"
          "Lead 运行中单独重置自身且无排队或控制卡时延迟至本轮成功结束，进程重启不保证保留未落盘请求。", {
        "group_id": GROUP_ID, "topic_id": TOPIC_ID,
        "member_name": {"type": "string", "minLength": 1, "description": "显示名或显示名-槽位"},
        "reason": {"type": "string", "maxLength": 160},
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
    _tool("list_pending_controls", "列出待审批和待回答卡片，默认跨全部未归档群聊。", {
        "group_id": GROUP_ID, "topic_id": TOPIC_ID,
    }),
    _tool("respond_approval", "按 session_id 或唯一成员名处理审批，option_id 为 null 时拒绝。", {
        **CONTROL_TARGET, "approval_id": ID, "option_id": {"type": ["string", "null"]},
    }, ("group_id", "approval_id", "option_id")),
    _tool("answer_question", "按 session_id 或唯一成员名回答整张提问卡，answers 为 null 时跳过。", {
        **CONTROL_TARGET, "question_id": ID,
        "answers": {"type": ["array", "null"], "items": {
            "type": "object", "additionalProperties": False, "required": ["id"],
            "properties": {
                "id": ID, "selected": {"type": "array", "items": {"type": "string"}},
                "custom_text": {"type": ["string", "null"]},
                "custom": {"type": ["string", "null"], "description": "custom_text 的别名，二者仅传一个"},
            },
        }},
    }, ("group_id", "question_id", "answers")),
    _tool("create_group", "创建群聊和初始话题，可同时添加成员。", {
        "name": ID, "workspace_id": ID, "description": {"type": "string"},
        "members": {"type": "array", "items": {
            "type": "object", "properties": MEMBER_FIELDS, "additionalProperties": False,
            "required": ["display_name", "runner_id"],
        }},
    }, ("name", "workspace_id")),
    _tool("update_group", "修改群聊，归档会停止全部话题接力。lead_member_id 为 null 时清除 Lead。", {
        "group_id": GROUP_ID, "name": ID, "description": {"type": "string"},
        "archived": {"type": "boolean"}, "lead_member_id": {"type": ["string", "null"]},
    }, ("group_id",)),
    _tool("add_member", "添加群成员，可通过 list_runners 查询可选配置。", {
        "group_id": GROUP_ID, **MEMBER_FIELDS,
    }, ("group_id", "display_name", "runner_id")),
    _tool("remove_member", "按 member_id 或 member_name 移除空闲成员。force 会先停止所有话题中的该成员。", {
        "group_id": GROUP_ID, "member_id": ID, "member_name": ID, "force": {"type": "boolean", "default": False},
    }, ("group_id",)),
    _tool("rename_topic", "重命名指定话题。", {
        "group_id": GROUP_ID, "topic_id": TOPIC_ID, "title": TOPIC_TITLE,
    }, ("group_id", "topic_id", "title")),
    _tool("mark_topic_read", "清零话题未读。多个并行话题时必须指定 topic_id。", {
        "group_id": GROUP_ID, "topic_id": TOPIC_ID,
    }, ("group_id",)),
    _tool("request_user_decision", "向外部助手发起需要用户拍板的结构化决策卡片请求。"
          "同 (group_id, topic_id, idempotency_key) 幂等不重发事件；单话题最多 3 条 pending 决策。", {
        "group_id": GROUP_ID,
        "topic_id": TOPIC_ID,
        "idempotency_key": {"type": "string", "minLength": 1, "maxLength": 128,
                            "description": "幂等键，省略时按标题和选项生成稳定哈希"},
        "title": {"type": "string", "minLength": 1, "maxLength": 200},
        "summary": {"type": "string", "maxLength": 2000},
        "options": {
            "type": "array", "minItems": 1, "maxItems": 6,
            "items": REQUEST_DECISION_OPTION_SCHEMA,
        },
        "allow_freeform": {"type": "boolean", "default": True},
    }, ("group_id", "title", "summary", "options")),
    _tool("resolve_user_decision", "提交用户拍板的决策结果。已解决决策幂等返回，不重复向群聊派发。", {
        "group_id": GROUP_ID,
        "decision_id": ID,
        "selected_option_id": {"type": ["string", "null"]},
        "custom_text": {"type": ["string", "null"]},
    }, ("group_id", "decision_id")),
    _tool("list_pending_decisions", "列出待用户拍板的决策请求，默认跨全部未归档群聊。", {
        "group_id": GROUP_ID, "topic_id": TOPIC_ID,
    }),
]
TOOL_NAMES = {tool["name"] for tool in TOOLS}


def sanitize_event_id(raw: str) -> str:
    cleaned = EVENT_ID_INVALID_CHARS.sub("_", str(raw or ""))
    if not cleaned:
        return f"evt_{uuid.uuid4().hex}"
    if len(cleaned) > 128:
        digest = hashlib.sha256(str(raw).encode("utf-8")).hexdigest()[:16]
        return f"{cleaned[:111]}_{digest}"
    return cleaned


def _decision_idempotency_key(group_id, topic_id, title, options):
    canonical = json.dumps(
        {"group_id": group_id, "topic_id": topic_id, "title": title, "options": options},
        ensure_ascii=False, sort_keys=True, separators=(",", ":"),
    )
    return f"auto:{hashlib.sha256(canonical.encode('utf-8')).hexdigest()[:32]}"


def _normalize_decision_options(raw_options):
    if not isinstance(raw_options, list) or not 1 <= len(raw_options) <= 6:
        raise ValueError("决策选项须为 1 到 6 项")
    normalized = []
    seen_ids = set()
    for item in raw_options:
        if not isinstance(item, dict):
            raise ValueError("决策选项须为对象")
        option_id = str(item.get("id") or "").strip()
        label = str(item.get("label") or "").strip()
        description = str(item.get("description") or "").strip()
        if not option_id or len(option_id) > 64:
            raise ValueError("选项 id 须为 1 到 64 个字符")
        if option_id in seen_ids:
            raise ValueError(f"选项 id 重复：{option_id}")
        if not label or len(label) > 120:
            raise ValueError("选项 label 须为 1 到 120 个字符")
        if len(description) > 500:
            raise ValueError("选项 description 不能超过 500 个字符")
        seen_ids.add(option_id)
        normalized.append({
            "id": option_id,
            "label": label,
            "description": description,
            "recommended": bool(item.get("recommended", False)),
        })
    return normalized


def register_events(app):
    def registered(ok, _result, error):
        if not ok:
            app.log("warning", (error or {}).get("message", "注册群聊 MCP 事件失败"))

    app.rpc("mcp.register_events", {"events": EVENTS}, registered)


def emit_event(app, name, data, *, event_id=None, timestamp_ms=None, callback=None):
    params = {"name": name, "data": data}
    if event_id is not None:
        params["event_id"] = sanitize_event_id(event_id)
    if timestamp_ms is not None:
        params["timestamp_ms"] = timestamp_ms

    def emitted(ok, result, error):
        if not ok:
            app.log("warning", (error or {}).get("message", f"发射群聊 MCP 事件 {name} 失败"))
        if callback is not None:
            callback(ok, result, error)

    app.rpc("mcp.emit_event", params, emitted)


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


def _without_avatars(result):
    # 展示配置（尤其 Mac 本机图片路径）不属于模型可编排的成员执行配置。
    for key in ("member", "group"):
        if key in result:
            result[key].pop("avatar", None)
    for key in ("members", "groups"):
        for record in result.get(key, ()):
            record.pop("avatar", None)
    return result


def _tool_result(result):
    _without_avatars(result)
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


def _resolve_member(app, group, args):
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
    return by_id or by_name


def _update_member(app, group, args, *, is_bot, is_group_lead):
    member = _resolve_member(app, group, args)
    patch = {key: args[key] for key in args.keys() & (MEMBER_CONFIG_FIELDS | {"display_name"})}
    if not patch:
        raise ValueError("请至少指定一个要修改的成员字段")
    if "max_concurrency" in patch:
        # JSON Schema integer 也接受 2.0 这样的整数值。
        patch["max_concurrency"] = int(patch["max_concurrency"])
    if not is_bot and "is_lead" in patch:
        raise ValueError("仅 Bot 可修改 is_lead")
    if not is_bot and not is_group_lead:
        switch = any(key in patch and patch[key] != member[key] for key in ("runner_id", "model"))
        maximum = patch.get("max_concurrency", member["max_concurrency"])
        if any(mid == member["id"] and (switch or (slot or 1) > maximum)
               for _, mid, slot in app.store.session_bindings.values()):
            raise ValueError("仅本群 Lead 或 Bot 可修改会解绑会话的成员配置")
    return app.apply_member_changes(group["id"], member, patch, strict_idle=True)


def _new_member(app, args):
    runner = app.runners.get(args["runner_id"], {})
    model = args.get("model", app.default_member_model(runner))
    config = {
        "model": model, "thinking_level": ui.member_max_thinking_level(runner, model, None),
        "service_tier": None, "permission_mode": None, "role_prompt": "", "is_lead": False,
        "max_concurrency": 1, **{key: args[key] for key in args.keys() & MEMBER_FIELDS.keys()},
    }
    maximum = config["max_concurrency"]
    if isinstance(maximum, float) and maximum.is_integer():
        config["max_concurrency"] = int(maximum)
    return app.validate_member_selection(None, config)


def _groups(app, args):
    groups = []
    for group in app.store.list_groups(args.get("include_archived", False)):
        if args.get("only_unread") and not group["unread_count"]:
            continue
        topics = [topic for topic in app.store.topic_messages_summary(group["id"]) if topic["status"] == "active"]
        activity = max([group["updated_at_ms"], *(topic["updated_at_ms"] for topic in topics)])
        if "updated_after_ms" in args and activity <= args["updated_after_ms"]:
            continue
        latest = max(topics, key=lambda topic: topic["latest_message_id"] or 0, default={})
        for field in ("latest_message_id", "last_message_sender", "last_message_preview", "last_message_at_ms"):
            group[field] = latest.get(field)
        group.update(last_activity_at_ms=activity, active_topic_count=len(topics),
                     running_count=0, queued_count=0, waiting_count=0, stalled_count=0)
        for topic in topics:
            for key, value in app.orchestrator.topic_counts(group["id"], topic["id"]).items():
                group[key] += value
        group["has_attention"] = any(group[key] > 0 for key in ("unread_count", "waiting_count", "stalled_count"))
        if args.get("only_attention") and not group["has_attention"]:
            continue
        if args.get("only_active") and not (group["running_count"] or group["queued_count"]):
            continue
        groups.append(group)
    return groups


def _controls(app, args):
    store = app.store
    if "group_id" in args:
        group = store.get_group(args["group_id"])
        if not group:
            raise KeyError("未找到群聊")
        groups = [group]
    else:
        groups = store.list_groups()
    if "topic_id" in args:
        topic = store.get_topic(args["topic_id"])
        if not topic or topic["group_id"] not in {group["id"] for group in groups}:
            raise ValueError("未找到群聊话题")
    controls = []
    for group in groups:
        topics = [topic] if "topic_id" in args else store.list_topics(group["id"], status="active")
        for current in topics:
            if current["group_id"] != group["id"]:
                continue
            for card in app.orchestrator.controls_for_topic(group["id"], current["id"]):
                member = card["member"]
                kind = "approval" if card["approval"] else "question"
                data = card[kind]
                controls.append({
                    **data, "title": data.get("title") or data.get("message") or ("待审批" if kind == "approval" else "待回答"),
                    "control_type": kind, "control_id": data[f"{kind}_id"],
                    "group_id": group["id"], "group_name": group["name"],
                    "topic_id": current["id"], "topic_title": current["title"],
                    "session_id": member["session_id"], "member_id": member["id"],
                    "member_name": member["display_name"], "instance_slot": member.get("instance_slot"),
                })
    return controls


def _validate_answers(questions, answers):
    remaining = {question["id"]: question for question in questions}
    if not isinstance(answers, list) or not answers or len(answers) != len(questions):
        raise ValueError("必须回答所有问题，或传入 null 跳过")
    normalized = []
    for answer in answers:
        question = remaining.pop(answer.get("id"), None)
        if not question:
            raise ValueError("问题 ID 无效或重复")
        selected = answer.get("selected", [])
        options = {option["value"] for option in question.get("options", [])}
        if len(set(selected)) != len(selected) or not set(selected) <= options:
            raise ValueError("答案选项无效或重复")
        if "custom" in answer:
            if "custom_text" in answer:
                raise ValueError("请仅指定一种自定义回答")
            answer = dict(answer)
            answer["custom_text"] = answer.pop("custom")
        custom = answer.get("custom_text")
        if custom is not None and (not custom.strip() or (options and not (
            question.get("allow_custom") or question.get("allow_other") or question.get("custom")
        ))):
            raise ValueError("不允许该自定义回答")
        count = len(selected) + bool(custom)
        if not count or (count > 1 and not question.get("multi_select")):
            raise ValueError("回答数量不符合题目要求")
        normalized.append(answer)
    return normalized


def _respond(app, group, tool, args, reply):
    relay = app.orchestrator
    name = args.get("member_name", "").strip().casefold()
    if "session_id" in args:
        member = app.store.member_for_session(args["session_id"])
        if not member or member["group_id"] != group["id"] or args.get("topic_id", member["topic_id"]) != member["topic_id"]:
            raise ValueError("会话不属于指定群聊或话题")
        if "member_name" in args and name not in (
            member["display_name"].casefold(), execution_name(member, member.get("instance_slot")).casefold(),
        ):
            raise ValueError("session_id 与 member_name 必须指向同一成员及槽位")
    else:
        topic_id = _resolve_topic(app.store, group, tool, args, None, is_bot=True)
        matches = [
            item for item in relay.group_executions(group["id"], topic_id=topic_id, include_unused=True)
            if name in (item["display_name"].casefold(), execution_name(item, item.get("instance_slot")).casefold())
        ]
        if len(matches) != 1:
            raise ValueError("请提供 session_id 或唯一的 member_name（可含槽位后缀）")
        member = matches[0]
    sid = member["session_id"]
    approval = tool == "respond_approval"
    kind, field = ("approval", "option_id") if approval else ("question", "answers")
    control = (relay.approvals if approval else relay.questions).get(sid)
    id_field = f"{kind}_id"
    if not control or control[id_field] != args[id_field] or control.get("session_id", sid) != sid:
        raise ValueError("会话没有匹配的待处理控制卡")
    if field not in args:
        raise ValueError(f"必须显式传入 {field}")
    value = args[field]
    summary = {"session_id": sid, id_field: args[id_field]}
    if approval:
        if value is not None and not any(option["id"] == value for option in control["options"]):
            raise ValueError("审批选项无效")
        summary.update(responded=True, denied=value is None)
    else:
        if value is not None:
            value = _validate_answers(control["questions"], value)
        summary.update(answered=True, skipped=value is None, answered_count=len(value or []))
    if reply is None:
        raise ValueError("控制卡需要异步回执")
    relay.respond_control(kind, sid, args[id_field], {field: value},
                          lambda ok: reply(_tool_result(summary) if ok else None))


def resolve_user_decision(app, decision, *, selected_option_id, resolved_by, custom_text=None,
                          sender_type="user", sender_id=None, reply=None):
    """桌面和外部助手共享同一次状态转换，只有首次拍板才派发。"""
    store = app.store
    group_id = decision["group_id"]
    decision_id = decision["decision_id"]
    if decision["status"] == "cancelled":
        raise ValueError("该决策已取消")
    if decision["status"] == "resolved":
        updated, is_first = decision, False
    else:
        if selected_option_id is not None:
            selected_option_id = str(selected_option_id).strip()
            if not selected_option_id:
                raise ValueError("selected_option_id 不能为空字符串")
        if custom_text is not None:
            custom_text = str(custom_text).strip() or None
        if selected_option_id is None and custom_text is None:
            raise ValueError("selected_option_id 与 custom_text 至少提供其一")
        matched_option = None
        if selected_option_id is not None:
            matched_option = next(
                (opt for opt in decision["options"] if opt["id"] == selected_option_id), None,
            )
            if matched_option is None:
                raise ValueError("所选决策选项无效")
        if custom_text is not None and selected_option_id is not None and not decision["allow_freeform"]:
            raise ValueError("该决策不允许在选项外补充自由文本")
        resolution = {
            "selected_option_id": selected_option_id,
            "selected_option_label": matched_option["label"] if matched_option else None,
            "custom_text": custom_text,
        }
        updated, is_first = store.resolve_decision(group_id, decision_id, resolution, resolved_by)
    result = {
        "decision_id": decision_id,
        "group_id": group_id,
        "topic_id": updated["topic_id"],
        "status": "resolved",
        "already_resolved": not is_first,
        "resolution": updated["resolution"],
        "resolved_by": updated["resolved_by"],
    }
    app.decision_picks.pop(decision_id, None)
    if not is_first:
        return _tool_result(result)

    decision_topic_id = updated["topic_id"]
    members = store.list_members(group_id, topic_id=decision_topic_id)
    topic_group = store.get_group(group_id, decision_topic_id)
    target_name = None
    lead_id = topic_group.get("lead_member_id") if topic_group else None
    if lead_id:
        lead = next((m for m in members if m["id"] == lead_id), None)
        if lead:
            target_name = lead["display_name"]
    if not target_name and updated.get("requester_id"):
        requester = next((m for m in members if m["id"] == updated["requester_id"]), None)
        if requester:
            target_name = updated["requester_name"]
    mention = f"@{target_name} " if target_name else ""
    parts = [f"{mention}[决策已拍板 decision_id={updated['decision_id']}] {updated['title']}"]
    if matched_option:
        parts.append(f"选择：{matched_option['label']}（{matched_option['id']}）")
    if custom_text:
        parts.append(f"补充说明：{custom_text}")
    message_content = "\n".join(parts)

    def make_resolved(posted):
        return _tool_result({**result, "message_id": posted["id"], "dispatches": posted["dispatches"]})

    posted = app.orchestrator.post_message(
        group_id, message_content, sender_type=sender_type, sender_id=sender_id,
        sender_name=resolved_by if sender_type == "bot" else None,
        topic_id=decision_topic_id, delivery_mode="queue",
        on_dispatched=(lambda message: reply(make_resolved(message))) if reply is not None else None,
    )
    return None if reply is not None else make_resolved(posted)


def call_tool(app, params, reply=None):
    tool = params["tool_name"]
    if tool not in TOOL_NAMES:
        raise KeyError("未找到群聊工具")
    args = params["arguments"]
    store = app.store
    caller = params.get("caller")
    if "caller_target" in params or tool == "reset_member":
        is_bot = params.get("caller_target") == "bots"
    else:
        is_bot = caller in app.bots and caller not in app.runners
    if not is_bot and (tool in BOT_ONLY or (tool == "update_member" and "permission_mode" in args)):
        raise ValueError("仅 Bot 可执行该操作或修改 permission_mode")
    if is_bot and tool in RUNNER_ONLY:
        raise ValueError("仅执行器可发起用户决策请求")
    # 只信任宿主绑定的调用会话，工具参数中的目标成员或话题可能与调用者不同。
    if caller and not is_bot:
        app.orchestrator.record_session_activity(caller)
    if tool == "create_group":
        if args["workspace_id"] not in app.workspaces:
            raise ValueError("请选择可用的工作区")
        members = [_new_member(app, item) for item in args.get("members", ())]
        group = store.create_group(args["name"], args["workspace_id"], args.get("description", ""), members=members)
        app.group_changed(group["id"])
        register_resources(app)
        result = {"group": group, "members": store.list_members(group["id"]), "topic_id": group["topic_id"]}
    elif tool == "list_pending_controls":
        result = {"controls": _controls(app, args)}
    elif tool == "list_pending_decisions":
        group_id_arg = args.get("group_id")
        topic_id_arg = args.get("topic_id")
        if group_id_arg is not None and not store.get_group(group_id_arg):
            raise KeyError("未找到群聊")
        if topic_id_arg is not None:
            topic = store.get_topic(topic_id_arg)
            if not topic:
                raise ValueError("未找到群聊话题")
            if group_id_arg is not None:
                if topic["group_id"] != group_id_arg:
                    raise ValueError("未找到群聊话题")
            else:
                topic_group = store.get_group(topic["group_id"])
                if not topic_group or topic_group["archived"]:
                    raise ValueError("未找到群聊话题")
        result = {"decisions": store.list_pending_decisions(group_id_arg, topic_id_arg)}
    elif tool == "list_runners":
        result = {"runners": [
            _runner_info(runner) for runner in app.runners.values()
            if runner["available"] or args.get("include_unavailable")
        ]}
    elif tool == "list_groups":
        result = {"groups": _groups(app, args)}
    else:
        group = store.get_group(args["group_id"])
        if group is None:
            raise KeyError("未找到群聊")
        group_id = group["id"]
        caller_member = None if is_bot else store.member_for_session(caller)
        caller_topic = caller_member["topic_id"] if caller_member and caller_member["group_id"] == group_id else None
        is_group_lead = caller_topic is not None and caller_member["is_lead"]
        if tool == "update_member":
            return _tool_result(_update_member(app, group, args, is_bot=is_bot, is_group_lead=is_group_lead))
        if tool in {"respond_approval", "answer_question"}:
            return _respond(app, group, tool, args, reply)
        member = caller_member
        topic_id = group["topic_id"]
        if tool in TOPIC_TOOLS or tool in {"archive_topic", "reopen_topic", "rename_topic"}:
            topic_id = _resolve_topic(store, group, tool, args, caller_topic, is_bot=is_bot)
        if topic_id and topic_id != group["topic_id"]:
            group = store.get_group(group_id, topic_id)
        if tool == "list_topics":
            topics = store.topic_messages_summary(group_id)
            for topic in topics:
                topic.update(app.orchestrator.topic_counts(group_id, topic["id"]))
            result = {"topics": topics, "active_topic_id": group["active_topic_id"]}
        elif tool == "mark_topic_read":
            store.mark_topic_read(topic_id)
            app.clear_session_unread(group_id, topic_id=topic_id)
            app.group_changed(group_id)
            result = {"topic_id": topic_id, "unread_count": 0}
        elif tool == "rename_topic":
            result = {"topic": store.update_topic(topic_id, title=args["title"])}
            app.sync_session_tags()
            app.group_changed(group_id)
        elif tool == "update_group":
            changes = {key: args[key] for key in args.keys() & {"name", "description", "archived", "lead_member_id"}}
            if not changes:
                raise ValueError("请指定群聊修改项")

            def before_archive():
                for topic in store.list_topics(group_id):
                    app.orchestrator.stop(group_id, topic_id=topic["id"])
                    app.dirty_unread_sessions.pop(topic["id"], None)

            updated = store.update_group(group_id, before_archive=before_archive, **changes)
            if updated["archived"] and app.group_id == group_id:
                groups = store.list_groups()
                app.select_group(groups[0]["id"] if groups else None)
            app.sync_session_tags()
            app.group_changed(group_id)
            register_resources(app)
            result = {"group": updated}
        elif tool == "add_member":
            if group["archived"]:
                raise ValueError("已归档群聊不能添加成员")
            result = {"member": store.add_member(group_id, **_new_member(app, args))}
            app.sync_session_tags()
            app.group_changed(group_id)
        elif tool == "remove_member":
            target = _resolve_member(app, group, args)
            response = _tool_result({"removed": True, "member_id": target["id"]})
            force = args.get("force", False)
            if force and reply is None:
                raise ValueError("强制移除需要异步回执")
            app.orchestrator.remove_member(group_id, target, force, lambda ok: reply(response if ok else None) if force else None)
            return None if force else response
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
                    "context_percent": max((item["context_percent"] for item in slots
                                            if item["context_percent"] is not None), default=None),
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
            if member is not None and caller_topic == topic_id:
                instance_slot = member.get("instance_slot")
                sender_type, sender_id, sender_name = "member", member["id"], execution_name(member, instance_slot)
            elif is_bot:
                sender_type, sender_id, sender_name = "bot", caller, app.bots.get(caller, caller)
            elif member is not None and member["group_id"] == group_id and caller_topic != topic_id:
                # 跨话题保留真实成员署名，但不传 sender_id/instance_slot，避免误绑定目标话题里的同名成员会话与接力状态。
                sender_type, sender_id = "member", None
                sender_name = f"{execution_name(member, member.get('instance_slot'))}（跨话题）"
            else:
                sender_type, sender_id, sender_name = "member", caller, f"执行器 · {caller}"
            posted = app.orchestrator.post_message(
                group_id, args.get("content", ""), sender_type=sender_type, sender_id=sender_id,
                sender_name=sender_name, reply_to_msg_id=args.get("reply_to_msg_id"), instance_slot=instance_slot,
                topic_id=topic_id, images=args.get("images"), delivery_mode=args.get("delivery_mode", "queue"),
                on_dispatched=(lambda message: reply(_post_result(message))) if reply is not None else None,
            )
            return None if reply is not None else _post_result(posted)
        elif tool in {"stop_member", "reset_member"}:
            if tool == "reset_member" and not (is_bot or (is_group_lead and caller_topic == topic_id)):
                raise ValueError("仅当前话题的群聊 Lead 或 Bot 可重置成员上下文")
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
            if tool == "reset_member":
                actor = app.bots.get(caller, caller or "Bot") if is_bot else execution_name(
                    caller_member, caller_member.get("instance_slot"),
                )
                return _tool_result(app.orchestrator.reset_member_context(
                    group_id, member["id"], slot, topic_id=topic_id, caller_session_id=None if is_bot else caller,
                    actor_name=actor, reason=args.get("reason", "").strip(),
                ))
            app.orchestrator.stop_member(group_id, member["id"], slot, topic_id=topic_id)
            result = {"stopped": True, "target": execution_name(member, slot)}
        elif tool == "request_user_decision":
            if group["archived"]:
                raise ValueError("已归档群聊不能发起决策")
            topic = store.get_topic(topic_id)
            if topic is None or topic["status"] != "active":
                raise ValueError("已归档话题不能发起决策")
            title = str(args.get("title") or "").strip()
            if not title or len(title) > 200:
                raise ValueError("决策标题须为 1 到 200 个字符")
            summary = str(args.get("summary") or "").strip()
            if len(summary) > 2000:
                raise ValueError("决策摘要不能超过 2000 个字符")
            options = _normalize_decision_options(args.get("options"))
            allow_freeform = bool(args.get("allow_freeform", True))
            raw_key = args.get("idempotency_key")
            if raw_key is not None:
                idempotency_key = str(raw_key).strip()
                if not idempotency_key or len(idempotency_key) > 128:
                    raise ValueError("idempotency_key 须为 1 到 128 个字符")
            else:
                idempotency_key = _decision_idempotency_key(group_id, topic_id, title, options)
            existing = store.find_decision_by_key(group_id, topic_id, idempotency_key)
            if existing is not None:
                result = {
                    "decision_id": existing["decision_id"],
                    "group_id": group_id,
                    "topic_id": topic_id,
                    "idempotency_key": idempotency_key,
                    "status": existing["status"],
                    "emitted": False,
                }
            else:
                if store.count_pending_decisions(group_id, topic_id) >= MAX_PENDING_DECISIONS_PER_TOPIC:
                    raise ValueError(
                        f"当前话题待决决策已达上限（{MAX_PENDING_DECISIONS_PER_TOPIC} 条），请等待用户拍板后再发起"
                    )
                if member is not None and caller_topic == topic_id:
                    requester_id = member["id"]
                    requester_name = execution_name(member, member.get("instance_slot"))
                elif member is not None and member["group_id"] == group_id and caller_topic != topic_id:
                    requester_id = None
                    requester_name = f"{execution_name(member, member.get('instance_slot'))}（跨话题）"
                else:
                    requester_id = caller
                    requester_name = f"执行器 · {caller}" if caller else "执行器"
                decision = store.create_decision(
                    group_id, topic_id, idempotency_key, requester_id, requester_name,
                    title, summary, options, allow_freeform,
                )
                app.group_changed(group_id)
                payload = {
                    "decision_id": decision["decision_id"],
                    "group_id": group_id,
                    "group_name": group["name"],
                    "topic_id": topic_id,
                    "topic_title": topic["title"],
                    "requester_name": requester_name,
                    "title": title,
                    "summary": summary,
                    "options": options,
                    "allow_freeform": allow_freeform,
                }
                emit_event(
                    app, "decision_required", payload,
                    event_id=f"decision_required:{decision['decision_id']}",
                )
                result = {
                    "decision_id": decision["decision_id"],
                    "group_id": group_id,
                    "topic_id": topic_id,
                    "idempotency_key": idempotency_key,
                    "status": "pending",
                    "emitted": True,
                }
        elif tool == "resolve_user_decision":
            decision_id = args["decision_id"]
            decision = store.get_decision(decision_id)
            if decision is None or decision["group_id"] != group_id:
                raise KeyError("在群聊中未找到该决策")
            return resolve_user_decision(
                app, decision, selected_option_id=args.get("selected_option_id"), custom_text=args.get("custom_text"),
                resolved_by=app.bots.get(caller, caller) if caller else "Bot", sender_type="bot", sender_id=caller,
                reply=reply,
            )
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
        result = _without_avatars({"groups": app.store.list_groups()})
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
