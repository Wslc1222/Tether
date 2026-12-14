"""Tether 用量面板，通过 stdin/stdout 交换 v3 JSON-RPC NDJSON。"""

from __future__ import annotations

import json
import math
import re
import sys
import time


MISSING = "未提供"
FOCUS_REQUEST = "initial-focus"
SUMMARY = "usage_summary"
REFRESH = "refresh_accounts"
GENERIC_LIMIT_LABELS = {"主要额度", "次要额度", "额度窗口"}
PANELS = {"context": "上下文", "cache": "缓存", "perf": "性能", "quota": "额度"}


def notify(event, **params):
    print(json.dumps({"event": event, "params": params}, ensure_ascii=False), flush=True)


def request(request_id, method, **params):
    print(json.dumps({"id": request_id, "method": method, "params": params}, ensure_ascii=False), flush=True)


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
    return {"kind": "text", "value": value, "style": style, "tone": tone, "max_lines": 1}


def key_value(*items):
    return {
        "kind": "key_value",
        "items": [{"key": label, "value": value} for label, value in items],
    }


def percent_label(percent):
    return f"{percent:.0f}%" if percent is not None else MISSING


def latency(ms):
    if ms is None:
        return MISSING
    if ms < 500:
        return f"{ms}ms"
    seconds = f"{ms / 1000:.2f}".rstrip("0").rstrip(".")
    return f"{seconds}s"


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
    group, _, suffix = label.rpartition(" · ")
    if minutes and (not suffix or suffix in GENERIC_LIMIT_LABELS or suffix == duration(minutes)):
        window = "每周" if minutes == 10080 else duration(minutes)
        return f"{group} · {window}" if group else window
    return label or "额度窗口"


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


def remaining_percent(limit):
    if limit.get("reached"):
        return 0.0
    used = limit.get("used_percent")
    return max(0.0, min(100.0, 100.0 - used)) if used is not None else None


def limit_summary(limit):
    remaining = remaining_percent(limit)
    if remaining is not None:
        return f"剩余 {percent_label(remaining)}"
    used, total = limit.get("used"), limit.get("limit")
    if used is not None or total is not None:
        value = f"{compact(used)} / {compact(total)}"
        return f"{value} {limit['unit']}" if limit.get("unit") else value
    return MISSING


def context_panel(usage, warn):
    used, window, percent = context_values(usage)
    context = MISSING
    if used is not None:
        context = compact(used)
        if percent is not None:
            context += f" / {compact(window)} ({percent_label(percent)})"
    remaining = max(0, window - used) if percent is not None else None
    turn = usage.get("last_turn") or {}
    total = usage.get("session_total") or {}
    turn_input, turn_output = normalized_input_tokens(turn), turn.get("output_tokens")
    turn_value = MISSING
    if turn_input is not None or turn_output is not None:
        turn_value = f"{compact(turn_input)} / {compact(turn_output)}"
    rows = [
        ("累计输入", compact(normalized_input_tokens(total))),
        ("累计输出", compact(total.get("output_tokens"))),
    ]
    if total.get("reasoning_tokens"):
        rows.append(("累计推理", compact(total["reasoning_tokens"])))
    rows.append(("累计总计", compact(total.get("total_tokens"))))
    return [
        progress("上下文占用", context, percent, risk(percent, warn)),
        key_value(("剩余空间", compact(remaining)), ("本轮输入 / 输出", turn_value)),
        {"kind": "divider"},
        key_value(*rows),
    ]


def cache_panel(usage):
    turn = usage.get("last_turn") or {}
    total = usage.get("session_total") or {}
    turn_input, cached = normalized_input_tokens(turn), turn.get("cached_input_tokens")
    percent = cache_percent(turn)
    missed = turn_input - cached if turn_input is not None and cached is not None else None
    rows = [("本轮命中", compact(cached)), ("本轮未命中", compact(missed))]
    if turn.get("cache_write_tokens") is not None:
        rows.append(("本轮缓存写入", compact(turn["cache_write_tokens"])))
    totals = [
        ("累计命中率", percent_label(cache_percent(total))),
        ("累计缓存命中", compact(total.get("cached_input_tokens"))),
        ("累计总输入", compact(normalized_input_tokens(total))),
    ]
    return [
        progress("本轮缓存命中率", percent_label(percent), percent,
                 "success" if percent is not None and percent >= 50 else "info"),
        key_value(*rows),
        {"kind": "divider"},
        key_value(*totals),
    ]


def performance_panel(usage):
    metrics = usage.get("last_turn_metrics") or {}
    if not any(value is not None for value in metrics.values()):
        return [text("执行器尚未提供本轮性能指标", "caption", "muted")]

    ttft, tps = metrics.get("ttft_ms"), metrics.get("output_tps")
    elapsed = latency(metrics.get("duration_ms"))
    if metrics.get("startup_ms") is not None:
        elapsed += f" · 启动 {latency(metrics['startup_ms'])}"
    generation, wait = latency(metrics.get("generation_ms")), latency(metrics.get("tool_and_wait_ms"))
    breakdown = f"{generation} / {wait}" if generation != MISSING or wait != MISSING else MISSING
    if metrics.get("tool_calls") is not None:
        breakdown += f" · {metrics['tool_calls']} 次"
    rows = [
        ("首正文 (TTFAT)", latency(metrics.get("first_text_ms"))),
        ("本轮总耗时", elapsed),
        ("净生成 / 工具等待", breakdown),
    ]
    reasoning, output = metrics.get("reasoning_tokens"), metrics.get("output_tokens")
    if reasoning is not None and output is not None and output > 0:
        rows.append(("推理占比", percent_label(100 * reasoning / output)))
    rate = f"{tps:.1f} tok/s" if tps is not None else MISSING
    if tps and tps > 0:
        rate += f" · TPOT {1000 / tps:.0f} ms/tok"
    return [
        key_value(("TTFT 首响（含思考）", latency(ttft)), ("净输出速率", rate)),
        {"kind": "divider"},
        key_value(*rows),
        text("速率已扣除工具与等待耗时", "caption", "muted"),
    ]


def quota_panel(runner_id, name, account):
    heading = [text(name, "label")]
    plan = (account.get("plan") or {}).get("label")
    if plan:
        heading.append({"kind": "badge", "label": plan, "tone": "muted"})
    items = [{"kind": "box", "direction": "row", "align": "center", "gap": "xs",
              "children": heading}]
    state = account.get("state")
    if state != "ok":
        status = {
            "unsupported": MISSING,
            "signed_out": "未登录",
            "error": account.get("message") or "获取额度失败",
        }.get(state, "尚未获取")
        return [*items, text(status, "caption", "warning" if state == "error" else "muted")]

    limits = account.get("limits")
    if not limits:
        return [*items, text(f"额度{MISSING}", "caption", "muted")]
    now = time.time() * 1000
    rings = []
    labels = [limit_label(limit) for limit in limits]
    groups = [label.split(" · ", 1)[0] for label in labels]
    for limit, label, group in zip(limits, labels, groups):
        remaining = remaining_percent(limit)
        resets = limit.get("resets_at_ms")
        if resets is None:
            caption, reset_label = "重置未知", f"重置时间{MISSING}"
            if remaining == 100:
                caption, reset_label = "未计时", "尚未使用（未开始计时）"
        elif resets > now:
            minutes = math.ceil((resets - now) / 60_000)
            reset_label = f"{duration(minutes)}后重置"
            if minutes >= 24 * 60:
                minutes -= minutes % 60
            caption = duration(minutes).replace(" ", "") + "后"
        else:
            caption, reset_label = "已到期", "已到重置时间"

        short = group
        if groups.count(group) > 1:
            minutes = limit.get("window_minutes")
            if label == group and minutes:
                window = "每周" if minutes == 10080 else duration(minutes)
                short = f"{group} {window}"
                label = f"{group} · {window}"
            else:
                short = label.replace(" · ", " ")
        ring = {
            "kind": "progress", "variant": "circle", "size": "sm",
            "label": short,
            "value_label": percent_label(remaining) if remaining is not None else "—",
            "caption": caption, "tooltip": f"{label} · {limit_summary(limit)} · {reset_label}",
        }
        if remaining is not None:
            ring["value"] = remaining / 100.0
        brand = label.lower()
        if limit.get("reached"):
            ring["tone"] = "danger"
        elif any(word in brand for word in ("claude", "anthropic", "sonnet", "opus", "haiku")):
            ring["color"] = "#D97757"
        elif "gemini" in brand or "google" in brand:
            ring["color"] = "#3B82F6" if "flash" in brand else "#6366F1"
        elif runner_id == "codex" or any(word in brand for word in ("codex", "openai", "gpt")):
            ring["tone"] = "neutral"
        else:
            ring["tone"] = "accent"
        rings.append(ring)
    wide_labels = len(set(groups)) < len(groups)
    items.append({
        "kind": "grid", "columns": 2 if len(rings) in (1, 2, 4) or wide_labels else 3,
        "gap": "xs", "min_column_width": 76, "children": rings,
    })
    return items


class UsagePanel:
    def __init__(self):
        # 输入区只跟随指挥台，浮卡只读取当前业务焦点。
        self.active_session_id = None
        self.focus = None
        self.sessions = {}
        self.runners = {}
        self.accounts = {}
        self.settings = {}
        self.popover_visible = False
        self.page = "context"
        self.refresh_requests = {}
        self.refresh_sequence = 0

    def handle_reply(self, frame):
        request_id = frame["id"]
        if request_id == FOCUS_REQUEST:
            # 新焦点事件可能先于启动查询回执到达。
            if self.focus is None:
                self.handle("app.focus_changed", frame.get("result") or {})
        elif self.refresh_requests.pop(request_id, None) is not None:
            self.render_popover()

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
            request(FOCUS_REQUEST, "app.get_focus_context")
            self.render_footer()
            return
        elif event == "app.focus_changed":
            if self.focus != params:
                self.focus = params
                self.render_popover()
            return
        elif event == "app.changed":
            session_id = params["app"].get("active_session_id")
            if session_id == self.active_session_id:
                return
            self.active_session_id = session_id
            self.render_footer()
            return
        elif event in ("core.session_updated", "core.usage_updated", "core.session_deleted"):
            if event == "core.session_updated":
                session = params["session"]
                session_id = session["id"]
                if self.sessions.get(session_id) == session:
                    return
                self.sessions[session_id] = session
            else:
                session_id = params["session_id"]
                if event == "core.session_deleted":
                    self.sessions.pop(session_id, None)
                else:
                    session = self.sessions.setdefault(session_id, {"id": session_id})
                    session["usage"] = params["usage"]
            if session_id == self.active_session_id:
                self.render_footer()
            if self.focus and session_id == self.focus.get("session_id"):
                if event == "core.session_deleted":
                    self.focus = {**self.focus, "session_id": None}
                self.render_popover()
            return
        elif event == "core.runners_updated":
            self.runners = {item["id"]: item for item in params["runners"]}
        elif event == "core.account_updated":
            account = params["account"]
            self.accounts[account["runner_id"]] = account
        elif event == "settings.updated":
            self.settings = params["settings"]
        elif event == "ui.slot_state":
            if params["slot"] == "popover" and params["visible"] != self.popover_visible:
                self.popover_visible = params["visible"]
                self.render_popover()
            return
        elif event == "ui.action":
            action = params["action_id"]
            if action == "open_panel":
                panel = (params.get("payload") or {}).get("panel")
                if panel not in PANELS or (self.focus is not None and not self.focus.get("session_id")):
                    return
                if self.popover_visible and self.page == panel:
                    notify("ui.set_popover", open=False, action_id=SUMMARY)
                    return
                self.page = panel
                self.render_popover()
                notify("ui.set_popover", open=True, action_id=SUMMARY)
                return
            if action in ("page_prev", "page_next"):
                if not self.focus or not self.focus.get("session_id"):
                    return
                pages = list(PANELS)
                step = -1 if action == "page_prev" else 1
                self.page = pages[(pages.index(self.page) + step) % len(pages)]
                self.render_popover()
                return
            elif action == REFRESH:
                runner_ids = [
                    runner_id for runner_id, runner in self.runners.items() if runner.get("available")
                ]
                if not runner_ids:
                    notify("app.toast", message="暂无可刷新额度的执行器", tone="warning")
                    return
                for runner_id in runner_ids:
                    if runner_id in self.refresh_requests.values():
                        continue
                    self.refresh_sequence += 1
                    request_id = f"refresh-{self.refresh_sequence}"
                    self.refresh_requests[request_id] = runner_id
                    request(request_id, "core.refresh_account", runner_id=runner_id)
                notify("app.toast", message="已请求刷新额度", tone="info")
                self.render_popover()
                return
            else:
                return
        else:
            return
        self.render_footer()
        self.render_popover()

    def render_footer(self):
        session = self.sessions.get(self.active_session_id) or {}
        usage = session.get("usage") or {}
        account = self.accounts.get(session.get("runner_id")) or {}
        warn = self.settings.get("warn_context_percent", 80)
        items = []
        if self.settings.get("show_footer", True):
            def item(key, label, tooltip, *, tone="muted", panel=None):
                items.append({
                    "id": key, "label": label, "tone": tone if tone in {"warning", "danger"} else "muted",
                    "tooltip": tooltip, "action_id": "open_panel",
                    "popover_trigger": True, "payload": {"panel": panel or key},
                })

            used, window, percent = context_values(usage)
            if used is not None:
                value = f"{percent:.0f}%" if percent is not None else compact(used)
                item("context", f"上下文 {value}", f"上下文占用 {compact(used)} / {compact(window)}",
                     tone=risk(percent, warn))
            turn = usage.get("last_turn") or {}
            turn_input = normalized_input_tokens(turn)
            cache = cache_percent(turn)
            if cache is not None:
                item("cache", f"缓存 {cache:.0f}%",
                     f"本轮缓存命中 {turn['cached_input_tokens']:,} / {turn_input:,}")
            metrics = usage.get("last_turn_metrics") or {}
            tps, ttft = metrics.get("output_tps"), metrics.get("ttft_ms")
            if self.settings.get("show_perf_capsule", True) and (tps is not None or ttft is not None):
                rate = f"{tps:.0f} tok/s" if tps is not None else None
                delay = f"首响 {latency(ttft)}" if ttft is not None else None
                item("perf", " · ".join(filter(None, (rate, delay))),
                     " · ".join(filter(None, (
                         f"净输出速率 {tps:.1f} tok/s" if rate else None,
                         f"TTFT 首响 {latency(ttft)}" if delay else None,
                     ))))
            limits = account.get("limits")
            if account.get("state") == "ok" and limits:
                limit = pick_footer_limit(limits, session.get("model"))
                remaining = remaining_percent(limit)
                tone = "muted"
                if remaining is not None and remaining <= 20:
                    tone = "danger" if remaining <= 5 else "warning"
                value = f"剩 {percent_label(remaining)}" if remaining is not None else limit_summary(limit)
                tooltip = " · ".join(
                    f"{limit_label(entry)} {limit_summary(entry)}" for entry in limits
                )
                item("account", f"{limit_label(limit)} {value}", tooltip, panel="quota", tone=tone)
        notify("ui.set_status_items", items=items)

    def render_popover(self):
        if not self.popover_visible or self.focus is None:
            return
        session_id = self.focus.get("session_id")
        session = self.sessions.get(session_id) or {}
        usage = session.get("usage") or {}
        warn = self.settings.get("warn_context_percent", 80)
        page = self.page if session_id else "quota"
        title = PANELS[page]
        left, right = [], []
        if page == "quota":
            right.append({"kind": "button", "label": "刷新额度", "action_id": REFRESH,
                          "icon": "refresh-cw", "icon_only": True, "tone": "ghost", "size": "xs"})
        if session_id:
            title += f" · {list(PANELS).index(page) + 1}/{len(PANELS)}"
            left.append({"kind": "button", "label": "‹", "action_id": "page_prev",
                         "tone": "ghost", "size": "xs", "tooltip": "上一页"})
            right.append({"kind": "button", "label": "›", "action_id": "page_next",
                          "tone": "ghost", "size": "xs", "tooltip": "下一页"})
        header = {
            "kind": "box", "direction": "row", "align": "center", "gap": "xs",
            "children": [
                {"kind": "box", "direction": "row", "width": 48, "children": left},
                {"kind": "box", "grow": True, "children": [
                    {**text(title, "caption"), "align": "center"},
                ]},
                {"kind": "box", "direction": "row", "justify": "end", "gap": "none",
                 "width": 48, "children": right},
            ],
        }
        if page == "quota":
            active_runner = session.get("runner_id")
            runner_ids = dict.fromkeys([
                *([active_runner] if active_runner else []),
                *self.focus.get("runner_ids", []), *self.runners, *self.accounts,
            ])
            # 浮卡由宿主统一纵向滚动，避免嵌套滚动区。
            content = []
            for runner_id in runner_ids:
                if content:
                    content.append({"kind": "divider"})
                name = self.runners.get(runner_id, {}).get("display_name") or runner_id
                content.append({
                    "kind": "column", "gap": "xs",
                    "children": quota_panel(runner_id, name, self.accounts.get(runner_id, {})),
                })
            if not runner_ids:
                content.append(text("暂无执行器", "caption", "muted"))
            if self.refresh_requests:
                content.insert(0, {**text("正在刷新额度…", "caption", "muted"), "shimmer": True})
        elif page == "context":
            content = context_panel(usage, warn)
        elif page == "cache":
            content = cache_panel(usage)
        else:
            content = performance_panel(usage)

        root = {
            "kind": "box", "min_height": 168, "gap": "sm", "children": [header, *content],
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
            elif "ok" in frame:
                panel.handle_reply(frame)
        except (ValueError, TypeError, KeyError, AttributeError, ArithmeticError):
            notify("app.log", level="warning", message="忽略无法处理的宿主消息")


if __name__ == "__main__":
    main()
