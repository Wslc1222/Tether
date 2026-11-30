#!/usr/bin/env python3
"""Tether 路线 1 声明式 UI 插件最小示例（v3 JSON-RPC NDJSON）。"""

import json
import sys


def notify(event: str, **params) -> None:
    sys.stdout.write(
        json.dumps({"event": event, "params": params}, ensure_ascii=False) + "\n"
    )
    sys.stdout.flush()


def render(event_count: int) -> None:
    notify(
        "ui.render",
        slot="right_panel",
        root={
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
    )
    notify(
        "ui.set_status_items",
        items=[{"id": "event-count", "label": f"{event_count} 条会话事件"}],
    )


def main() -> None:
    event_count = 0
    for raw in sys.stdin:
        raw = raw.strip()
        if not raw:
            continue
        frame = json.loads(raw)
        event = frame.get("event")
        params = frame.get("params") or {}
        if event == "host.init":
            if params.get("protocol_version") != 3:
                sys.exit("需要 Tether 插件协议 v3")
            render(event_count)
        elif event == "core.session_event":
            event_count += 1
            render(event_count)
        elif event == "ui.action" and params.get("action_id") == "refresh":
            render(event_count)
        elif event == "host.shutdown":
            break


if __name__ == "__main__":
    main()
