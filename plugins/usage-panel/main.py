"""Tether 用量面板，通过 stdin/stdout 交换 v3 JSON-RPC NDJSON。"""

import json
import math
import re
import sys
import time


MISSING = "未提供"
SUMMARY = "usage_summary"
REFRESH = "refresh_accounts"
GENERIC_LIMIT_LABELS = {"主要额度", "次要额度", "额度窗口"}


def notify(event, **params):
    print(json.dumps({"event": event, "params": params}, ensure_ascii=False), flush=True)


def compact(tokens):
    if tokens is None:
        return MISSING
    for divisor, suffix in ((1_000_000_000, "B"), (1_000_000, "M"), (1_000, "k")):
        if tokens >= divisor:
            return f"{tokens / divisor:.1f}".rstrip("0").rstrip(".") + suffix
    return str(tokens)


def normalized_input_tokens(breakdown):
    input_tokens = breakdown.get("input_tokens")
    if input_tokens is None:
        return None
    cached = breakdown.get("cached_input_tokens")
    if cached is None or cached <= 0:
        return input_tokens
    cache_write = breakdown.get("cache_write_tokens") or 0
    if cached > input_tokens:
        return input_tokens + cached + cache_write
    output = breakdown.get("output_tokens")
    total = breakdown.get("total_tokens")
    if (
        output is not None
        and total is not None
        and input_tokens + output != total
        and input_tokens + cached + cache_write + output == total
    ):
        return input_tokens + cached + cache_write
    return input_tokens


def cache_percent(turn):
    total = normalized_input_tokens(turn)
    cached = turn.get("cached_input_tokens")
    if total is None or total <= 0 or cached is None or cached < 0:
        return None
    return 100 * cached / total


def risk(percent, warn=80, danger=95):
    if percent is None:
        return "muted"
    if percent >= danger:
        return "danger"
    return "warning" if percent > warn else "info"


def text(value, style="body", tone=None):
    return {"kind": "text", "value": value, "style": style, "tone": tone}


def progress(label, value, percent, tone):
    if percent is None:
        return {
            "kind": "key_value",
            "items": [{"key": label, "value": value, "tone": tone}],
        }
    return {
        "kind": "progress",
        "label": label,
        "value": max(0, min(1, percent / 100)),
        "value_label": value,
        "tone": tone,
    }


def context_values(usage):
    context = usage.get("context") or {}
    used = context.get("used_tokens")
    window = context.get("window_tokens")
    percent = 100 * used / window if used is not None and window and window > 0 else None
    return used, window, percent


def duration(minutes):
    days, remainder = divmod(minutes, 24 * 60)
    hours, minutes = divmod(remainder, 60)
    return " ".join(
        f"{value} {unit}"
        for value, unit in ((days, "天"), (hours, "小时"), (minutes, "分"))
        if value
    ) or "0 分"


def limit_label(limit):
    minutes = limit.get("window_minutes")
    label = (limit.get("label") or "").strip()
    if " · " in label:
        group, suffix = label.split(" · ", 1)
        if suffix in GENERIC_LIMIT_LABELS and minutes:
            return f"{group} · {duration(minutes)}"
        return label
    return duration(minutes) if minutes else label or "额度窗口"


def label_tokens(text):
    return {token for token in re.split(r"[^a-z0-9]+", (text or "").lower()) if len(token) >= 3}


def pick_footer_limit(limits, model):
    if not limits:
        return None
    if len(limits) == 1 or not model:
        return limits[0]
    model_tokens = label_tokens(model)
    if not model_tokens:
        return limits[0]
    for limit in limits:
        label = limit.get("label") or ""
        group = label.split(" · ", 1)[0] if " · " in label else label
        if model_tokens & label_tokens(group):
            return limit
    return limits[0]


def limit_value(limit):
    if limit.get("reached"):
        return "已触顶"
    percent = limit.get("used_percent")
    if percent is not None:
        return f"{percent:.0f}%"
    used, total = limit.get("used"), limit.get("limit")
    if used is not None or total is not None:
        value = f"{compact(used)} / {compact(total)}"
        return f"{value} {limit['unit']}" if limit.get("unit") else value
    return MISSING


def session_card(session, warn):
    usage = (session or {}).get("usage")
    if not usage or not any(usage.get(key) for key in ("context", "last_turn", "session_total")):
        return {
            "kind": "card",
            "title": "当前会话",
            "children": [text("执行器尚未提供用量", "caption", "muted")],
        }

    used, window, percent = context_values(usage)
    context = f"{compact(used)} / {compact(window)}"
    if percent is not None:
        context += f" ({percent:.0f}%)"
    turn = usage.get("last_turn") or {}
    turn_input = normalized_input_tokens(turn)
    cache = cache_percent(turn)
    total = usage.get("session_total") or {}
    total_values = {**total, "input_tokens": normalized_input_tokens(total)}
    return {
        "kind": "card",
        "title": "当前会话",
        "children": [
            progress("上下文占用", context, percent, risk(percent, warn)),
            {"kind": "grid", "columns": 2, "children": [
                {"kind": "stat", "label": "缓存命中率",
                 "value": f"{cache:.0f}" if cache is not None else MISSING,
                 "unit": "%" if cache is not None else None,
                 "tone": "success" if cache is not None and cache >= 50 else None},
                {"kind": "stat", "label": "本轮输入 / 输出",
                 "value": f"{compact(turn_input)} / {compact(turn.get('output_tokens'))}"},
            ]},
            {"kind": "section", "title": "会话累计 Token", "children": [
                {"kind": "key_value", "items": [
                    {"key": label, "value": f"{total_values[key]:,}" if total_values.get(key) is not None else MISSING,
                     "mono": total_values.get(key) is not None}
                    for key, label in (("input_tokens", "输入"), ("cached_input_tokens", "缓存命中"),
                                       ("output_tokens", "输出"), ("reasoning_tokens", "推理"),
                                       ("total_tokens", "总计"))
                ]},
            ]},
        ],
    }


def accounts_card(runners, accounts):
    sections = []
    now = time.time() * 1000
    for runner_id, runner in runners.items():
        account = accounts.get(runner_id) or {}
        state = account.get("state")
        if state == "ok":
            plan = account.get("plan") or {}
            plan_label = plan.get("label")
            limits = account.get("limits") or []
            items = []
            if plan_label or not limits:
                items.append({"kind": "key_value", "items": [
                    {"key": "套餐", "value": plan_label or MISSING},
                ]})
            if not limits:
                items.append(text(f"额度{MISSING}", "caption", "muted"))
            for limit in limits:
                percent = limit.get("used_percent")
                items.append(progress(
                    limit_label(limit), limit_value(limit), percent,
                    "danger" if limit.get("reached") else risk(percent),
                ))
                resets = limit.get("resets_at_ms")
                if resets is None:
                    if percent is not None and percent <= 0 and not limit.get("reached"):
                        reset_label = "尚未使用（未开始计时）"
                    else:
                        reset_label = f"重置时间{MISSING}"
                elif resets > now:
                    reset_label = f"{duration(math.ceil((resets - now) / 60_000))}后重置"
                else:
                    reset_label = "已到重置时间"
                items.append(text(reset_label, "caption", "muted"))
        else:
            status = {
                "unsupported": MISSING,
                "signed_out": "未登录",
                "error": account.get("message") or "获取额度失败",
            }.get(state, "尚未获取")
            items = [text(status, "caption", "warning" if state == "error" else "muted")]
        sections.append({
            "kind": "section",
            "title": runner.get("display_name") or runner_id,
            "children": items,
        })
    return {
        "kind": "card",
        "children": [
            {"kind": "row", "align": "center", "justify": "between", "wrap": False, "children": [
                text("执行器套餐与额度", "label"),
                {"kind": "button", "label": "刷新额度", "action_id": REFRESH,
                 "icon": "refresh-cw", "icon_only": True, "tone": "ghost", "size": "xs"},
            ]},
            *(sections or [{"kind": "empty_state", "title": "暂无执行器"}]),
        ],
    }


class UsagePanel:
    def __init__(self):
        self.active_session_id = None
        self.sessions = {}
        self.runners = {}
        self.accounts = {}
        self.settings = {}

    def handle(self, event, params):
        if event == "host.init":
            if params.get("protocol_version") != 3:
                sys.exit("需要 Tether 插件协议 v3")
            snapshot = params["snapshot"]
            self.active_session_id = params["app"].get("active_session_id")
            self.sessions = {item["id"]: item for item in snapshot.get("sessions", [])}
            self.runners = {item["id"]: item for item in snapshot.get("runners", [])}
            self.accounts = {item["runner_id"]: item for item in snapshot.get("accounts", [])}
            self.settings = params["settings"]
        elif event == "app.changed":
            self.active_session_id = params["app"].get("active_session_id")
        elif event == "core.session_updated":
            session = params["session"]
            self.sessions[session["id"]] = session
        elif event == "core.session_deleted":
            self.sessions.pop(params.get("session_id"), None)
        elif event == "core.runners_updated":
            self.runners = {item["id"]: item for item in params["runners"]}
        elif event == "core.account_updated":
            account = params["account"]
            self.accounts[account["runner_id"]] = account
        elif event == "settings.updated":
            self.settings = params["settings"]
        elif event == "ui.action":
            action = params["action_id"]
            if action == REFRESH:
                session = self.sessions.get(self.active_session_id)
                runner_ids = [session["runner_id"]] if session else [
                    runner_id for runner_id, runner in self.runners.items() if runner.get("available")
                ]
                if not runner_ids:
                    notify("app.toast", message="暂无可刷新额度的执行器", tone="warning")
                    return
                for runner_id in runner_ids:
                    notify("core.refresh_account", runner_id=runner_id)
                notify("app.toast", message="已请求刷新额度", tone="info")
                return
            if action != SUMMARY:
                return
        else:
            return
        self.render()

    def render(self):
        session = self.sessions.get(self.active_session_id)
        usage = ((session or {}).get("usage")) or {}
        account = self.accounts.get((session or {}).get("runner_id")) or {}
        warn = self.settings.get("warn_context_percent", 80)
        items = []
        if self.settings.get("show_footer", True):
            def item(key, label, icon, tone, tooltip):
                items.append({
                    "id": key, "label": label, "icon": icon, "tone": tone,
                    "tooltip": tooltip, "action_id": SUMMARY,
                })

            used, window, percent = context_values(usage)
            if used is not None:
                value = f"{percent:.0f}%" if percent is not None else compact(used)
                item("context", f"上下文 {value}", "gauge", risk(percent, warn),
                     f"上下文占用 {compact(used)} / {compact(window)}")
            turn = usage.get("last_turn") or {}
            turn_input = normalized_input_tokens(turn)
            cache = cache_percent(turn)
            if cache is not None:
                item("cache", f"缓存 {cache:.0f}%", "layers",
                     "success" if cache >= 50 else "info",
                     f"本轮缓存命中 {turn['cached_input_tokens']:,} / {turn_input:,}")
            limits = account.get("limits")
            if account.get("state") == "ok" and limits:
                limit = pick_footer_limit(limits, (session or {}).get("model"))
                label, value = limit_label(limit), limit_value(limit)
                if len(limits) > 1:
                    tooltip = " · ".join(
                        f"{limit_label(entry)} {limit_value(entry)}" for entry in limits
                    )
                else:
                    tooltip = f"{label}套餐额度 · {value}"
                item("account", f"{label} {value}", "clock",
                     "danger" if limit.get("reached") else risk(limit.get("used_percent")),
                     tooltip)
        notify("ui.set_status_items", items=items)

        runners = dict(self.runners)
        for runner_id in self.accounts:
            runners.setdefault(runner_id, {})
        root = {
            "kind": "column",
            "gap": "sm",
            "children": [
                session_card(session, warn),
                accounts_card(runners, self.accounts),
            ],
        }
        notify("ui.render", slot="popover", root=root)


def main():
    panel = UsagePanel()
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            frame = json.loads(line)
            event = frame.get("event")
            if event == "host.shutdown":
                break
            if event:
                panel.handle(event, frame.get("params") or {})
        except (ValueError, TypeError, KeyError, AttributeError, ArithmeticError):
            notify("app.log", level="warning", message="忽略无法处理的宿主消息")


if __name__ == "__main__":
    main()
