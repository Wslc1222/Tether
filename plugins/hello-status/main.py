#!/usr/bin/env python3
"""Tether 路线 1 声明式 UI 插件最小示例（NDJSON over stdin/stdout）。"""

import json
import sys


def emit(payload: dict) -> None:
    sys.stdout.write(json.dumps(payload, ensure_ascii=False) + "\n")
    sys.stdout.flush()


def render(event_count: int) -> None:
    emit(
        {
            "type": "render",
            "slot": "right_panel",
            "root": {
                "kind": "card",
                "title": "Tether 插件试错槽",
                "children": [
                    {
                        "kind": "text",
                        "value": f"已收到会话事件：{event_count} 条",
                    },
                    {
                        "kind": "button",
                        "label": "刷新状态",
                        "action_id": "refresh",
                    },
                ],
            },
        }
    )
    emit(
        {
            "type": "set_status_items",
            "items": [{"id": "event-count", "label": f"{event_count} 条会话事件"}],
        }
    )


def main() -> None:
    event_count = 0
    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        msg = json.loads(raw)
        msg_type = msg.get("type")
        if msg_type == "init":
            if msg.get("protocol_version") != 1:
                sys.exit("需要 Tether 插件协议 v1")
            render(event_count)
        elif msg_type == "session_event":
            event_count += 1
            render(event_count)
        elif msg_type == "action" and msg.get("action_id") == "refresh":
            render(event_count)
        elif msg_type == "shutdown":
            break


if __name__ == "__main__":
    main()
