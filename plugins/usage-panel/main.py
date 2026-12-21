"""Tether 用量面板，通过 stdin/stdout 交换 v3 JSON-RPC NDJSON。"""

from __future__ import annotations

import json
import re
import sys
import time
from pathlib import Path

plugin_dir = str(Path(__file__).resolve().parent)
if plugin_dir not in sys.path:
    sys.path.insert(0, plugin_dir)

from ledger import Ledger, normalized_input_tokens, remaining_percent
from analytics_ui import (Analysis, MISSING, compact, duration, limit_label, percent_label,
                          quota_tone, reset_caption, text)


ICONS = {"context": "layers", "cache": "archive", "perf": "clock", "quota": "gauge"}
FOCUS_REQUEST = "initial-focus"
SUMMARY = "usage_summary"
REFRESH = "refresh_accounts"
PANELS = {"context": "上下文", "cache": "缓存", "perf": "性能", "quota": "额度"}


def notify(event, **params):
    print(json.dumps({"event": event, "params": params}, ensure_ascii=False), flush=True)


def request(request_id, method, **params):
    print(json.dumps({"id": request_id, "method": method, "params": params}, ensure_ascii=False), flush=True)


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


def key_value(*items):
    return {
        "kind": "key_value",
        "items": [{"key": label, "value": value} for label, value in items],
    }


def latency(ms):
    if ms is None:
        return MISSING
    if ms < 500:
        return f"{ms}ms"
    seconds = f"{ms / 1000:.2f}".rstrip("0").rstrip(".")
    return f"{seconds}s"


def metric(label, used, total, percent, tone, fallback=MISSING):
    if percent is None:
        return [key_value((label, fallback))]
    return [
        {"kind": "stat", "label": label, "value": percent_label(percent),
         "unit": f"{compact(used)} / {compact(total)}"},
        {"kind": "progress", "variant": "bar", "value": max(0, min(1, percent / 100)),
         "tone": tone, "tooltip": f"{compact(used)} / {compact(total)} ({percent_label(percent)})"},
    ]


def context_values(usage):
    context = usage.get("context") or {}
    used = context.get("used_tokens")
    window = context.get("window_tokens")
    percent = 100 * used / window if used is not None and window and window > 0 else None
    return used, window, percent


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
    remaining = max(0, window - used) if percent is not None else None
    turn = usage.get("last_turn") or {}
    total = usage.get("session_total") or {}
    turn_input, turn_output = normalized_input_tokens(turn), turn.get("output_tokens")
    rows = [
        ("累计输入", compact(normalized_input_tokens(total))),
        ("累计输出", compact(total.get("output_tokens"))),
    ]
    if total.get("reasoning_tokens"):
        rows.append(("累计推理", compact(total["reasoning_tokens"])))
    rows.append(("累计总计", compact(total.get("total_tokens"))))
    return [
        *metric("上下文占用", used, window, percent, risk(percent, warn), compact(used)),
        key_value(("本轮输入", compact(turn_input)), ("本轮输出", compact(turn_output)),
                  ("剩余空间", compact(remaining))),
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
        *metric("本轮缓存命中率", cached, turn_input, percent,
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
    kpis = [
        {"kind": "stat", "label": "首响 TTFT", "value": latency(ttft)},
        {"kind": "stat", "label": "净速率", "value": f"{tps:.1f}" if tps is not None else MISSING,
         "unit": "tok/s"},
    ]
    rows = [
        (label, latency(metrics[key]))
        for label, key in (("首正文", "first_text_ms"), ("本轮总耗时", "duration_ms"),
                           ("启动", "startup_ms"), ("净生成", "generation_ms"),
                           ("工具等待", "tool_and_wait_ms"))
        if metrics.get(key) is not None
    ]
    if metrics.get("tool_calls") is not None:
        rows.append(("工具调用", f"{metrics['tool_calls']} 次"))
    reasoning, output = metrics.get("reasoning_tokens"), metrics.get("output_tokens")
    if reasoning is not None and output is not None and output > 0:
        rows.append(("推理占比", percent_label(100 * reasoning / output)))
    if tps and tps > 0:
        rows.append(("每个 token 耗时", f"{1000 / tps:.0f} ms/tok"))
    return [
        {"kind": "grid", "columns": 2, "gap": "sm", "children": [
            {"kind": "box", "surface": "inset", "padding": "sm", "radius": "md", "children": [stat]}
            for stat in kpis
        ]},
        *([key_value(*rows)] if rows else []),
        {"kind": "divider"},
        text("净速率已扣除工具与等待耗时", "caption", "muted"),
    ]


def quota_panel(name, account):
    heading = [text(name, "label")]
    plan = (account.get("plan") or {}).get("label")
    if plan:
        heading.append({"kind": "badge", "label": plan, "tone": "muted"})
    heading.extend([{"kind": "spacer", "size": "flex"}, text("剩余额度", "caption", "muted")])
    items = [{"kind": "box", "direction": "row", "align": "center", "gap": "xs",
              "children": heading}]
    state = account.get("state")
    if state != "ok":
        status = {
            "unsupported": "暂不支持额度查询",
            "signed_out": "未登录",
            "error": account.get("message") or "获取额度失败",
        }.get(state, "尚未获取")
        return [*items, text(status, "caption", "warning" if state == "error" else "muted")]

    limits = account.get("limits")
    if not limits:
        return [*items, text("暂无额度数据", "caption", "muted")]
    cards = []
    labels = [limit_label(limit) for limit in limits]
    groups = [label.split(" · ", 1)[0] for label in labels]
    for limit, label, group in zip(limits, labels, groups):
        remaining = remaining_percent(limit)
        tone = quota_tone(remaining)
        minutes = limit.get("window_minutes")
        reset = reset_caption(limit)
        short = group.replace("Gemini ", "").replace(" / ", "/")
        suffix = ""
        if groups.count(group) > 1:
            window = label.split(" · ")[-1]
            if minutes == 10080:
                window = "周"
            elif minutes:
                window = f"{minutes // 60}h" if minutes % 60 == 0 else f"{minutes}m"
            short = short.split("/")[0]
            suffix = f" {window}"
        elif short == "每周":
            short = "每周总额"
        elif minutes == 300 and short == duration(minutes):
            short = "5 小时窗"
        # 进度条标题与百分比共用约 120px，完整窗口名保留在提示中。
        width = sum(1 if c.isascii() else 2 for c in suffix)
        for index, char in enumerate(short):
            width += 1 if char.isascii() else 2
            if width > 10:
                short = short[:max(1, index - 1)] + "…"
                break
        short += suffix
        cards.append({
            "kind": "box", "surface": tone if tone in ("warning", "danger") else "inset",
            "radius": "md", "padding": "xs", "children": [{
                "kind": "progress", "variant": "bar", "label": short,
                "value": remaining / 100 if remaining is not None else None,
                "value_label": percent_label(remaining), "tone": tone, "caption": reset,
                "tooltip": f"{name} · {label} · {limit_summary(limit)} · {reset}",
            }],
        })
    items.append({"kind": "grid", "columns": 2, "gap": "xs", "children": cards})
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
        self.no_session_page = "quota"
        self.refresh_requests = {}
        self.refresh_sequence = 0
        self.tab_visible = False
        self.dialog_id = None
        self.dialog_sequence = 0

    @property
    def current_page(self):
        return self.page if self.focus and self.focus.get("session_id") else self.no_session_page

    def handle_reply(self, frame):
        request_id = frame["id"]
        if request_id == FOCUS_REQUEST:
            # 新焦点事件可能先于启动查询回执到达。
            if self.focus is None:
                self.handle("app.focus_changed", frame.get("result") or {})
        elif self.refresh_requests.pop(request_id, None) is not None:
            if not frame["ok"]:
                notify("app.toast", message="刷新额度失败，请稍后重试", tone="warning")
            self.render_popover()
            self.render_analysis()
        elif self.dialog_id is not None and request_id == self.dialog_id:
            self.dialog_id = None
            if not frame["ok"]:
                notify("app.toast", message="无法打开自定义天数对话框", tone="warning")
                return
            result = frame.get("result") or {}
            if not result.get("submitted"):
                return
            days = (result.get("values") or {}).get("days")
            if type(days) not in (float, int) or not 1 <= days <= 365 or int(days) != days:
                notify("app.toast", message="请输入 1 至 365 的整数", tone="warning")
                return
            self.analysis.change("custom_days", {"value": int(days)})
            self.render_analysis()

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
            workspaces = {w["id"]: w["name"] for w in snapshot.get("workspaces", [])}
            self.ledger = Ledger(params.get("data_dir"), self.sessions, self.accounts, workspaces)
            self.analysis = Analysis(int(self.settings.get("default_analysis_days", "7")))
            return
        elif event == "app.focus_changed":
            if self.focus != params:
                self.focus = params
                if self.popover_visible:
                    self.render_footer()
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
            if event == "core.session_deleted":
                self.ledger.delete_session(session_id)
            else:
                self.ledger.record_session_usage(session, session.get("usage") or {})
            focused = self.focus and session_id == self.focus.get("session_id")
            if focused and event == "core.session_deleted":
                self.focus = {**self.focus, "session_id": None}
            if session_id == self.active_session_id or (focused and event == "core.session_deleted"):
                self.render_footer()
            if focused:
                self.render_popover()
            self.render_analysis()
            return
        elif event == "core.workspace_changed":
            self.ledger.workspaces = {w["id"]: w["name"] for w in params["workspaces"]}
            self.render_analysis()
            return
        elif event == "core.runners_updated":
            self.runners = {item["id"]: item for item in params["runners"]}
        elif event == "core.account_updated":
            account = params["account"]
            self.accounts[account["runner_id"]] = account
            self.ledger.record_account(account)
        elif event == "settings.updated":
            days = params["settings"].get("default_analysis_days", "7")
            if self.settings.get("default_analysis_days", "7") != days:
                self.analysis.change("analysis_days", {"value": days})
            self.settings = params["settings"]
        elif event == "ui.slot_state":
            if params["slot"] == "command_tab":
                self.tab_visible = params["visible"]
                self.render_analysis()
            elif params["slot"] == "popover" and params["visible"] != self.popover_visible:
                self.popover_visible = params["visible"]
                if self.focus is not None:
                    self.render_footer()
                self.render_popover()
            return
        elif event == "ui.action":
            action = params["action_id"]
            payload = params.get("payload") or {}
            if action == "open_analytics":
                notify("ui.set_popover", open=False)
                notify("ui.set_command_tab", open=True, title="用量分析", icon="gauge", focus=True)
                self.render_analysis(opening=True)
                return
            if action == "analysis_session":
                sid = payload.get("session_id")
                if sid in self.sessions:
                    notify("app.navigate", view="command", session_id=sid)
                return
            if action == "analysis_custom":
                self.dialog_sequence += 1
                self.dialog_id = f"days-{self.dialog_sequence}"
                request(self.dialog_id, "ui.show_dialog", title="自定义天数", submit_label="应用",
                        fields=[dict(key="days", kind="number", label="天数", required=True,
                                     min=1, max=365, step=1, default=self.analysis.days or 7)])
                return
            if action.startswith("analysis_"):
                if self.analysis.change(action, payload):
                    self.render_analysis()
                return
            if action == "close_panel":
                notify("ui.set_popover", open=False)
                return
            if action in ("open_panel", "set_page"):
                panel = payload.get("panel" if action == "open_panel" else "value")
                if panel not in PANELS:
                    return
                if action == "open_panel" and self.popover_visible and self.current_page == panel:
                    notify("ui.set_popover", open=False, action_id=SUMMARY)
                    return
                if self.focus is not None and not self.focus.get("session_id"):
                    self.no_session_page = panel
                else:
                    self.page = panel
                if self.popover_visible:
                    self.render_footer()
                    self.render_popover()
                else:
                    notify("ui.set_popover", open=True, action_id=SUMMARY)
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
                self.render_analysis()
                return
            else:
                return
        else:
            return
        self.render_footer()
        self.render_popover()
        self.render_analysis()

    def render_analysis(self, opening=False):
        if opening or self.tab_visible:
            notify("ui.render", slot="command_tab", root=self.analysis.render(self))

    def render_footer(self):
        session = self.sessions.get(self.active_session_id) or {}
        usage = session.get("usage") or {}
        account = self.accounts.get(session.get("runner_id")) or {}
        warn = self.settings.get("warn_context_percent", 80)
        items = []
        if self.settings.get("show_footer", True):
            def item(key, label, tooltip, *, tone="muted", panel=None):
                panel = panel or key
                items.append({
                    "active": self.popover_visible and self.current_page == panel,
                    "icon": ICONS[panel],
                    "id": key, "label": label, "tone": tone if tone in {"warning", "danger"} else "muted",
                    "tooltip": tooltip, "action_id": "open_panel",
                    "popover_trigger": True, "payload": {"panel": panel},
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
                item("perf", rate or delay,
                     " · ".join(filter(None, (
                         f"净输出速率 {tps:.1f} tok/s" if rate else None,
                         f"TTFT 首响 {latency(ttft)}" if delay else None,
                     ))))
            limits = account.get("limits")
            if account.get("state") == "ok" and limits:
                limit = pick_footer_limit(limits, session.get("model"))
                remaining = remaining_percent(limit)
                runner_id = session["runner_id"]
                name = self.runners.get(runner_id, {}).get("display_name") or runner_id
                tooltip = "\n".join([
                    name, *(f"{limit_label(entry)} · {limit_summary(entry)} · {reset_caption(entry)}"
                            for entry in limits),
                ])
                item("account", f"额度 {percent_label(remaining)}", tooltip,
                     panel="quota", tone=quota_tone(remaining))
        notify("ui.set_status_items", items=items)

    def render_popover(self):
        if not self.popover_visible or self.focus is None:
            return
        session_id = self.focus.get("session_id")
        session = self.sessions.get(session_id) or {}
        usage = session.get("usage") or {}
        warn = self.settings.get("warn_context_percent", 80)
        page = self.current_page
        header = {
            "kind": "box", "direction": "row", "align": "center", "gap": "xs",
            "children": [
                text("用量面板", "label"), {"kind": "spacer", "size": "flex"},
                {"kind": "button", "label": "刷新额度", "action_id": REFRESH,
                 "icon": "refresh-cw", "icon_only": True, "tone": "ghost", "size": "xs",
                 "tooltip": "正在刷新额度…" if self.refresh_requests else "刷新额度",
                 "disabled": bool(self.refresh_requests)},
                {"kind": "button", "label": "用量分析", "action_id": "open_analytics",
                 "icon": "maximize-2", "icon_only": True, "tone": "ghost", "size": "xs",
                 "tooltip": "在新标签页打开会话用量分析"},
                {"kind": "button", "label": "关闭", "action_id": "close_panel",
                 "icon": "close", "icon_only": True, "tone": "ghost", "size": "xs"},
            ],
        }
        tabs = {
            "kind": "segmented", "key": "usage-pages", "full_width": True,
            "action_id": "set_page", "selected": page,
            "options": [{"value": key, "label": label} for key, label in PANELS.items()],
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
                name = self.runners.get(runner_id, {}).get("display_name") or runner_id
                content.append({
                    "kind": "column", "gap": "xs",
                    "children": quota_panel(name, self.accounts.get(runner_id, {})),
                })
            if not runner_ids:
                content.append(text("暂无执行器", "caption", "muted"))
        elif not any(usage.get(key) for key in ("context", "last_turn", "session_total", "last_turn_metrics")):
            content = [
                {"kind": "empty_state", "title": "发送首条消息后显示用量统计" if session_id else "选择会话后查看用量"},
                {"kind": "divider"},
                {"kind": "button", "label": "查看执行器额度", "icon": "gauge",
                 "action_id": "set_page", "payload": {"value": "quota"}, "full_width": True},
            ]
        elif page == "context":
            content = context_panel(usage, warn)
        elif page == "cache":
            content = cache_panel(usage)
        else:
            content = performance_panel(usage)

        if page == "quota" or not session_id:
            content.append({"kind": "button", "label": "打开会话用量分析", "action_id": "open_analytics",
                            "icon": "maximize-2", "full_width": True})
        root = {
            "kind": "box", "min_height": 168, "gap": "sm", "children": [header, tabs, *content],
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
