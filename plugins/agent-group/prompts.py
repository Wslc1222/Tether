"""成员身份、增量上下文和交接摘要使用的提示词。"""

from __future__ import annotations

import re
from textwrap import indent
from typing import Any

from store import message_text
from ui import member_max_thinking_level, member_thinking_levels


def _detail_text(raw: str) -> str:
    value = raw.replace("\r\n", "\n").replace("\r", "\n")
    value = re.sub(r"\A(?:[^\S\n]*\n)+|(?:\n[^\S\n]*)+\Z", "", value)
    if "\n" not in value:
        return value.strip()
    # Keep authored Markdown blocks intact. Give consecutive lines in plain
    # paragraphs explicit breaks, since GPUI collapses soft breaks to spaces.
    if "```" in value or "~~~" in value:
        return value
    paragraphs = re.split(r"(\n(?:[^\S\n]*\n)+)", value)
    for index in range(0, len(paragraphs), 2):
        lines = paragraphs[index].split("\n")
        if len(lines) > 1 and not any(
            re.match(r" {0,3}(?:[#>`~|<=]|[-+*](?:\s|$)|\d{1,9}[.)](?:\s|$))|(?: {4}|\t)", line)
            for line in lines
        ):
            for line_index, line in enumerate(lines[:-1]):
                line = line.rstrip()
                lines[line_index] = line if line.endswith("\\") else line + "\\"
            paragraphs[index] = "\n".join(lines)
    return "".join(paragraphs)


def build_identity_prompt(
    group: dict[str, Any], member: dict[str, Any], members: list[dict[str, Any]],
    runners: dict[str, dict] | None = None, sessions: dict[str, dict] | None = None,
    instance_slot: int | None = None, *, topic: dict | None = None,
) -> str:
    group_id = group.get("id")
    group_tag = f"{group['name']} | `group_id={group_id}`" if group_id else group["name"]
    name = member["display_name"]
    identity = f"[群聊：{group_tag}] 你是「{name}」。"
    if instance_slot is not None:
        identity = f"[群聊：{group_tag}] 你是「{name}-{instance_slot}」（角色模板：{name}）。"
    topic_hint = ""
    if topic:
        topic_hint = f"`topic_id={topic['id']}`"
        if topic["title_custom"]:
            topic_hint = f"{topic['title']} | {topic_hint}"
    details = [
        ("话题", topic_hint),
        ("群简介", group["description"]),
        ("角色", member["role_prompt"]),
        ("限制", "本次只读，不修改工作区文件。" if member["permission_mode"] == "read_only" else ""),
        ("交接摘要", group["summary"].encode("utf-8")[:12_000].decode("utf-8", errors="ignore")),
    ]
    sections = [" ".join(identity.split())]
    info = []
    for label, raw in details:
        value = _detail_text(raw)
        if "\n" in value:
            info.append(f"- **{label}**：\n\n{indent(value, '  ')}")
        elif value:
            info.append(f"- **{label}**：{value}")
    if info:
        sections.append("\n".join(info))
    roster = []
    runners = runners or {}
    sessions = sessions or {}
    for item in members:
        name = " ".join(item["display_name"].split())
        details = ["Lead"] if item["is_lead"] else []
        if item.get("max_concurrency", 1) > 1:
            details.append(f"最多 {item['max_concurrency']} 个任务，可用 `@{name}-1`、`@{name}-2` 分派")
        runner = runners.get(item.get("runner_id"), {})
        session = sessions.get(item.get("session_id"), {})
        model = item.get("model") or session.get("model")
        levels = member_thinking_levels(runner, model)
        maximum = member_max_thinking_level(runner, model, item.get("thinking_level"))
        if maximum is not None:
            details.append(f"思考档位：`{'/'.join(levels[:levels.index(maximum) + 1])}`，最大：`{maximum}`")
        attrs = f"（{'；'.join(details)}）" if details else ""
        roster.append(f"- **@{name}**{attrs}")
    sections.append("\n\n".join(part for part in ("#### 成员", "\n".join(roster)) if part))
    rules = ["- 直接回复群聊；交接用 `@显示名[档位]`（对方仅见 `@对方` 之后内容）。"]
    if group.get("lead_member_id"):
        rules.append(
            "- 非 Lead 成员完成自动接力任务后，若无需交接给特定成员，直接汇报即可。"
            "本轮分派的任务全部完成后，系统会自动汇回 Lead，无需各自提前点名 Lead。"
        )
    rules.extend([
        "- 省略档位时使用成员的最大思考程度，指定档位时不可超过该上限。",
        "- 常规进度与结果直接在本轮回复中输出，不要调用 `post_group_message`；"
        '忙碌成员的追问默认排队，仅在需要向忙碌成员插话时调用 `post_group_message` 并传 `delivery_mode="steer"`，'
        "停止单个成员或槽位用 `stop_member`。",
        "- 所有群聊 MCP 工具（查群历史、`post_group_message`、`stop_member`、`request_user_decision` 等）"
        '仅使用本地 `tether` MCP（原生挂载的 `tether` 工具或 `mcp-cli -c "$TETHER_MCP_CONFIG"`），'
        "严禁通过 `codex_apps` 等云端桥接调用 Tether。",
    ])
    if member.get("is_lead"):
        rules.append(
            "- 用 `get_group` 查看成员及槽位的 `context_percent`。"
            "切换无关任务、上下文偏高或需干净重跑时，可用 `reset_member` 即时清空指定成员或槽位的上下文，仅 Lead 或 Bot 可调用，不改写话题交接摘要。"
        )
    if topic:
        rules.append("- 通过 MCP 调用群聊工具时请显式传入当前 `topic_id`（工具支持该参数时）。")
    rules.append(
        "- 遇到需要用户拍板的方案/权衡选择时，在群消息中说清背景与选项后，"
        "调用 `request_user_decision`（传入稳定的 `idempotency_key`）提交结构化选项，"
        "以便外部助手向用户弹出选择卡片；普通进度汇报和已拍板决策不要调用。"
    )
    sections.append("#### 规则\n\n" + "\n".join(rules))
    return "\n\n".join(sections)


def _format_message(message: dict[str, Any]) -> str:
    prefix = f"引用 {message['sender_name']}" if message.get("quoted") else message["sender_name"]
    return f"[{prefix}] {message_text(message)}"


def build_prompt(messages: list[dict[str, Any]], identity: str = "", activity: str = "") -> str:
    context = "\n\n".join(_format_message(message) for message in messages)
    header = "\n\n".join(part for part in (identity, activity) if part)
    return f"{header}\n\n---\n\n{context}" if header and context else header or context


def build_summary_prompt(group: dict[str, Any], messages: list[dict[str, Any]]) -> str:
    summary = _detail_text(group["summary"])
    context = build_prompt(messages)
    return "\n\n".join(part for part in (
        f"为群聊「{group['name']}」写一份简洁的中文交接摘要，概括目标、决定、进展和待办。"
        "只归纳已有内容，不调用工具、不修改文件、不披露私密信息，也不点名交接。",
        f"#### 已有交接摘要\n\n{summary}" if summary else "",
        f"#### 消息历史\n\n{context}" if context else "",
    ) if part)
