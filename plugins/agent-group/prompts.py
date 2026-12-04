"""成员身份、增量上下文和交接摘要使用的提示词。"""

from __future__ import annotations

from typing import Any

from store import message_text
from ui import member_default_thinking_level, member_thinking_levels


def build_identity_prompt(
    group: dict[str, Any], member: dict[str, Any], members: list[dict[str, Any]],
    runners: dict[str, dict] | None = None, sessions: dict[str, dict] | None = None,
    instance_slot: int | None = None,
) -> str:
    group_id = group.get("id")
    group_tag = f"{group['name']} | group_id={group_id}" if group_id else group["name"]
    name = member["display_name"]
    identity = f"[群聊：{group_tag}] 你是「{name}」。"
    if instance_slot is not None:
        identity = f"[群聊：{group_tag}] 你是「{name}-{instance_slot}」（角色模板：{name}）。"
    details = [
        ("群简介", group["description"]),
        ("角色", member["role_prompt"]),
        ("限制", "本次只读，不修改工作区文件。" if member["permission_mode"] == "read_only" else ""),
        ("交接摘要", group["summary"]),
    ]
    header = [" ".join(identity.split())]
    header.extend(f"{label}：{value}" for label, raw in details if (value := " ".join(raw.split())))
    roster = []
    runners = runners or {}
    sessions = sessions or {}
    for item in members:
        name = " ".join(item["display_name"].split())
        details = ["Lead"] if item["is_lead"] else []
        if item.get("max_concurrency", 1) > 1:
            details.append(f"最多 {item['max_concurrency']} 个任务，可用 @{name}-1、@{name}-2 分派")
        runner = runners.get(item.get("runner_id"), {})
        session = sessions.get(item.get("session_id"), {})
        model = session.get("model", item.get("model"))
        levels = member_thinking_levels(runner, model)
        if levels:
            details.append(f"思考档位：{'/'.join(levels)}")
            default = item.get("thinking_level")
            if default not in levels:
                default = member_default_thinking_level(runner, model)
            if default not in levels:
                default = session.get("thinking_level")
            if default in levels:
                details.append(f"默认：{default}")
        roster.append(f"@{name}（{'，'.join(details)}）" if details else f"@{name}")
    return "\n".join([
        " ".join(header),
        "成员：" + "、".join(roster),
        "规则：直接回复群聊；交接用 @显示名[档位]（档位可省，对方仅见 @对方 之后内容）。"
        "查群历史用 `mcp-cli -c \"$TETHER_MCP_CONFIG\"`（`tether`）。",
    ])


def _format_message(message: dict[str, Any]) -> str:
    prefix = f"引用 {message['sender_name']}" if message.get("quoted") else message["sender_name"]
    return f"[{prefix}] {message_text(message)}"


def build_prompt(messages: list[dict[str, Any]], identity: str = "") -> str:
    context = "\n\n".join(_format_message(message) for message in messages)
    return "\n\n".join(part for part in (identity, context) if part)


def build_summary_prompt(group: dict[str, Any], messages: list[dict[str, Any]]) -> str:
    summary = f"已有交接摘要：{group['summary']}" if group["summary"] else ""
    return "\n\n".join(part for part in (
        f"为群聊「{group['name']}」写一份简洁的中文交接摘要，概括目标、决定、进展和待办。"
        "只归纳已有内容，不调用工具、不修改文件、不披露私密信息，也不点名交接。",
        summary,
        build_prompt(messages),
    ) if part)
