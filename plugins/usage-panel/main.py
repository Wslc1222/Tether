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

from ledger import Ledger, normalized_input_tokens, now_ms, remaining_percent
from analytics_ui import (
    Analysis,
    MISSING,
    action_button_style,
    bar_chart,
    build_recent_day_series,
    clamp_bar_value,
    compact,
    hero_card_style,
    kpi_tile_style,
    limit_label,
    meter_chart,
    panel_card_style,
    percent_label,
    quota_meter_items,
    quota_tone,
    reset_caption,
    ring_chart,
    text,
    tone_color,
)


ICONS = {"context": "layers", "cache": "archive", "perf": "clock", "quota": "gauge"}
FOCUS_REQUEST = "initial-focus"
SUMMARY = "usage_summary"
REFRESH = "refresh_accounts"
PANELS = {"context": "上下文", "cache": "缓存", "perf": "性能", "quota": "额度"}
CARD_QUOTA_WINDOW_LIMIT = 2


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


def context_values(usage):
    context = usage.get("context") or {}
    used = context.get("used_tokens")
    window = context.get("window_tokens")
    percent = 100 * used / window if used is not None and window and window > 0 else None
    return used, window, percent


def label_tokens(value):
    return {token for token in re.split(r"[^a-z0-9]+", (value or "").lower()) if len(token) >= 3}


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
    tone = risk(percent, warn)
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

    ring_value_label = percent_label(percent) if percent is not None else compact(used)
    ring_subtitle = "占用" if percent is not None else "Token"
    hero = {
        "kind": "box",
        "direction": "row",
        "align": "center",
        "gap": "sm",
        "node_style": hero_card_style(padding=(10, 12), radius=10, tone=tone),
        "children": [
            ring_chart(
                "ctx-ring",
                percent,
                tone_color(tone),
                size=76,
                ring_width=7,
                value_label=ring_value_label,
                subtitle=ring_subtitle,
            ),
            {
                "kind": "column",
                "gap": "xs",
                "grow": True,
                "children": [
                    {
                        "kind": "stat",
                        "label": "上下文占用",
                        "value": ring_value_label,
                        "unit": f"{compact(used)} / {compact(window)}" if window else None,
                        "tone": tone if tone in ("warning", "danger") else None,
                    },
                    key_value(
                        ("本轮输入", compact(turn_input)),
                        ("本轮输出", compact(turn_output)),
                        ("剩余空间", compact(remaining)),
                    ),
                ],
            },
        ],
    }
    totals_card = {
        "kind": "box",
        "direction": "column",
        "node_style": kpi_tile_style(padding=(8, 12), radius=8),
        "children": [key_value(*rows)],
    }
    return [hero, totals_card]


def cache_panel(usage):
    turn = usage.get("last_turn") or {}
    total = usage.get("session_total") or {}
    turn_input, cached = normalized_input_tokens(turn), turn.get("cached_input_tokens")
    percent = cache_percent(turn)
    tone = "success" if percent is not None and percent >= 50 else ("info" if percent is not None else "muted")
    missed = turn_input - cached if turn_input is not None and cached is not None else None
    rows = [("本轮命中", compact(cached)), ("本轮未命中", compact(missed))]
    if turn.get("cache_write_tokens") is not None:
        rows.append(("本轮缓存写入", compact(turn["cache_write_tokens"])))
    totals = [
        ("累计命中率", percent_label(cache_percent(total))),
        ("累计缓存命中", compact(total.get("cached_input_tokens"))),
        ("累计总输入", compact(normalized_input_tokens(total))),
    ]
    hero = {
        "kind": "box",
        "direction": "row",
        "align": "center",
        "gap": "sm",
        "node_style": hero_card_style(padding=(10, 12), radius=10),
        "children": [
            ring_chart(
                "cache-ring",
                percent,
                tone_color(tone),
                size=76,
                ring_width=7,
                subtitle="命中",
            ),
            {
                "kind": "column",
                "gap": "xs",
                "grow": True,
                "children": [
                    {
                        "kind": "stat",
                        "label": "本轮缓存命中率",
                        "value": percent_label(percent),
                        "unit": f"{compact(cached)} / {compact(turn_input)}" if turn_input else None,
                    },
                    key_value(*rows),
                ],
            },
        ],
    }
    totals_card = {
        "kind": "box",
        "direction": "column",
        "node_style": kpi_tile_style(padding=(8, 12), radius=8),
        "children": [key_value(*totals)],
    }
    return [hero, totals_card]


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
    nodes = [
        {
            "kind": "grid",
            "columns": 2,
            "gap": "sm",
            "children": [
                {
                    "kind": "box",
                    "direction": "column",
                    "node_style": kpi_tile_style(padding=(10, 12), radius=8, interactive=True),
                    "children": [stat],
                }
                for stat in kpis
            ],
        },
    ]
    if rows:
        nodes.append({
            "kind": "box",
            "direction": "column",
            "node_style": kpi_tile_style(padding=(8, 12), radius=8),
            "children": [key_value(*rows)],
        })
    nodes.append(text("净速率已扣除工具与等待耗时", "caption", "muted"))
    return nodes


def quota_card_nodes(name, account, runner_id, *, compact=False, meter_items=None):
    key_prefix = "quota" if compact else "panel-quota"
    heading = [text(name, "label")]
    plan = (account.get("plan") or {}).get("label")
    if plan:
        heading.append({"kind": "badge", "label": plan, "tone": "muted"})
    heading.extend([{"kind": "spacer", "size": "flex"}, text("剩余额度", "caption", "muted")])
    items = [{"kind": "box", "direction": "row", "align": "center", "gap": "xs",
              "children": heading}]
    state = account.get("state")
    worst_tone = None
    if state != "ok":
        status = {
            "unsupported": "暂不支持额度查询",
            "signed_out": "未登录",
            "error": account.get("message") or "获取额度失败",
        }.get(state, "尚未获取")
        items.append(text(status, "caption", "warning" if state == "error" else "muted"))
    elif not account.get("limits"):
        items.append(text("暂无额度数据", "caption", "muted"))
    else:
        limits = account["limits"]
        for limit in limits:
            t = quota_tone(remaining_percent(limit))
            if t == "danger":
                worst_tone = "danger"
                break
            if t == "warning":
                worst_tone = "warning"
        resolved = meter_items if meter_items is not None else quota_meter_items(limits)
        items.append(meter_chart(f"{key_prefix}-meter-{runner_id}", resolved, compact=compact))
    style = panel_card_style(padding=(4 if compact else 10, 12), radius=10, tone=worst_tone)
    if compact:
        style["gap"] = 2
    return {
        "kind": "box",
        "direction": "column",
        "gap": "xs",
        "key": f"{key_prefix}-card-{runner_id}",
        "node_style": style,
        "children": items,
    }


def open_analytics_button(label="打开会话用量分析"):
    return {
        "kind": "button",
        "label": label,
        "action_id": "open_analytics",
        "icon": "maximize-2",
        "size": "xs",
        "full_width": True,
        "node_style": action_button_style(radius=8),
    }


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
        self.panel_visible = False
        self.tab_visible = False
        self.active_surface_mode = None
        self.page = "context"
        self.no_session_page = "quota"
        self.quota_page = 0
        self.refresh_requests = {}
        self.refresh_sequence = 0
        self.dialog_id = None
        self.dialog_sequence = 0

    @property
    def current_page(self):
        return self.page if self.focus and self.focus.get("session_id") else self.no_session_page

    def _effective_session_id(self):
        if self.focus and self.focus.get("session_id"):
            return self.focus.get("session_id")
        return self.active_session_id

    def _ordered_runner_ids(self, session):
        active_runner = session.get("runner_id")
        focus_runners = (self.focus or {}).get("runner_ids", [])
        return list(dict.fromkeys([
            *([active_runner] if active_runner else []),
            *focus_runners, *self.runners, *self.accounts,
        ]))

    def _refresh_visible_surfaces(self):
        self.render_footer()
        self.render_popover()
        self.render_right_panel()
        self.render_analysis()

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
            self.render_right_panel()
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
                self.render_right_panel()
            return
        elif event == "app.changed":
            session_id = params["app"].get("active_session_id")
            if session_id == self.active_session_id:
                return
            self.active_session_id = session_id
            self.render_footer()
            self.render_right_panel()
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
            if focused or session_id == self.active_session_id:
                self.render_right_panel()
            self.render_analysis()
            return
        elif event == "core.workspace_changed":
            self.ledger.workspaces = {w["id"]: w["name"] for w in params["workspaces"]}
            self.render_right_panel()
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
        elif event == "ui.surface_changed":
            if params.get("entry_id") != SUMMARY:
                return
            mode = params.get("mode")
            visible = bool(params.get("visible"))
            if mode not in ("card", "panel", "tab"):
                return
            if visible:
                self.active_surface_mode = mode
                if mode == "card":
                    if not self.popover_visible:
                        self.popover_visible = True
                        if self.focus is not None:
                            self.render_footer()
                    self.render_popover()
                elif mode == "panel":
                    self.panel_visible = True
                    self.render_right_panel()
                elif mode == "tab":
                    self.tab_visible = True
                    self.render_analysis()
            elif self.active_surface_mode == mode:
                # 单视口关闭通知不得清零共享槽位可见态，持续刷新以聚合 ui.slot_state 为准。
                self.active_surface_mode = None
            return
        elif event == "ui.slot_state":
            slot = params["slot"]
            visible = bool(params["visible"])
            if slot == "command_tab":
                self.tab_visible = visible
                self.render_analysis()
            elif slot == "right_panel":
                self.panel_visible = visible
                self.render_right_panel()
            elif slot == "popover" and visible != self.popover_visible:
                self.popover_visible = visible
                if self.focus is not None:
                    self.render_footer()
                self.render_popover()
            return
        elif event == "ui.action":
            action = params["action_id"]
            payload = params.get("payload") or {}
            if action == "open_analytics":
                if params.get("slot") == "right_panel":
                    notify("ui.set_right_panel", open=False)
                else:
                    notify("ui.set_popover", open=False)
                notify("ui.set_command_tab", open=True, title="用量分析", icon="gauge", focus=True)
                self.render_analysis(opening=True)
                return
            if action == "close_right_panel":
                notify("ui.set_right_panel", open=False)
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
            if action == "quota_page":
                delta = payload.get("delta")
                if isinstance(delta, int) and not isinstance(delta, bool):
                    self.quota_page = max(0, self.quota_page + delta)
                    self.render_popover()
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
                self.render_right_panel()
                self.render_analysis()
                return
            else:
                return
        else:
            return
        self._refresh_visible_surfaces()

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
            runner_ids = self._ordered_runner_ids(session)
            # 按跨执行器的最坏情况预留两组标题、重置说明、翻页栏和分析按钮。
            entries = []
            total_slots = 0
            for runner_id in runner_ids:
                account = self.accounts.get(runner_id, {})
                limits = account.get("limits") if account.get("state") == "ok" else None
                weight = len(limits) if limits else 1
                entries.append((runner_id, account, limits, weight))
                total_slots += weight
            total_pages = max(1, (total_slots + CARD_QUOTA_WINDOW_LIMIT - 1) // CARD_QUOTA_WINDOW_LIMIT)
            self.quota_page = min(max(self.quota_page, 0), total_pages - 1)
            start = self.quota_page * CARD_QUOTA_WINDOW_LIMIT
            end = start + CARD_QUOTA_WINDOW_LIMIT
            cursor = 0
            content = []
            for runner_id, account, limits, weight in entries:
                r_start = cursor
                r_end = cursor + weight
                cursor = r_end
                lo = max(start, r_start)
                hi = min(end, r_end)
                if lo >= hi:
                    continue
                name = self.runners.get(runner_id, {}).get("display_name") or runner_id
                meter_items = None
                if limits:
                    meter_items = quota_meter_items(limits)[lo - r_start:hi - r_start]
                content.append(quota_card_nodes(
                    name, account, runner_id, compact=True, meter_items=meter_items,
                ))
            if total_pages > 1:
                content.append({
                    "kind": "row",
                    "key": "quota-pagination",
                    "align": "center",
                    "gap": "xs",
                    "wrap": False,
                    "node_style": {**kpi_tile_style(padding=(2, 6), radius=8), "flex_shrink": 0},
                    "children": [
                        {"kind": "button", "label": "上一页", "action_id": "quota_page",
                         "payload": {"delta": -1}, "icon": "chevron-left", "icon_only": True,
                         "tone": "ghost", "size": "xs", "disabled": self.quota_page <= 0},
                        {"kind": "spacer", "size": "flex"},
                        text(f"{self.quota_page + 1} / {total_pages} 页 · {total_slots} 项额度", "caption", "muted"),
                        {"kind": "spacer", "size": "flex"},
                        {"kind": "button", "label": "下一页", "action_id": "quota_page",
                         "payload": {"delta": 1}, "icon": "chevron-right", "icon_only": True,
                         "tone": "ghost", "size": "xs", "disabled": self.quota_page >= total_pages - 1},
                    ],
                })
            if not runner_ids:
                content.append(text("暂无执行器", "caption", "muted"))
        elif not any(usage.get(key) for key in ("context", "last_turn", "session_total", "last_turn_metrics")):
            content = [
                {"kind": "empty_state", "title": "发送首条消息后显示用量统计" if session_id else "选择会话后查看用量"},
                {"kind": "divider"},
                {"kind": "button", "label": "查看执行器额度", "icon": "gauge",
                 "action_id": "set_page", "payload": {"value": "quota"}, "full_width": True,
                 "node_style": action_button_style(radius=8)},
            ]
        elif page == "context":
            content = context_panel(usage, warn)
        elif page == "cache":
            content = cache_panel(usage)
        else:
            content = performance_panel(usage)

        footer = open_analytics_button()
        root = {
            "kind": "box",
            "min_height": 168,
            "gap": "sm",
            "children": [header, tabs, *content, footer],
        }
        if page == "quota":
            root["node_style"] = {"gap": 4}
            footer["node_style"]["flex_shrink"] = 0
        notify("ui.render", slot="popover", root=root)

    def render_right_panel(self):
        if not self.panel_visible:
            return
        session_id = self._effective_session_id()
        session = self.sessions.get(session_id) or {}
        usage = session.get("usage") or {}
        warn = self.settings.get("warn_context_percent", 80)

        header = {
            "kind": "box",
            "key": "right-panel-header",
            "direction": "row",
            "align": "center",
            "gap": "xs",
            "node_style": {
                "height": 42,
                "padding": [0, 10, 0, 12],
                "flex_shrink": 0,
                "bg": "$surface.island",
            },
            "children": [
                text("用量纵览", "label", node_style={"text_color": "$text.primary"}),
                {"kind": "spacer", "size": "flex"},
                {"kind": "button", "label": "刷新额度", "action_id": REFRESH,
                 "icon": "refresh-cw", "icon_only": True, "tone": "ghost", "size": "xs",
                 "tooltip": "正在刷新额度…" if self.refresh_requests else "刷新额度",
                 "disabled": bool(self.refresh_requests)},
                {"kind": "button", "label": "展开分析", "action_id": "open_analytics",
                 "icon": "maximize-2", "icon_only": True, "tone": "ghost", "size": "xs",
                 "tooltip": "在新标签页打开全宽用量分析"},
                {"kind": "button", "label": "关闭", "action_id": "close_right_panel",
                 "icon": "close", "icon_only": True, "tone": "ghost", "size": "xs"},
            ],
        }

        used, window, ctx_pct = context_values(usage)
        ctx_tone = risk(ctx_pct, warn)
        turn = usage.get("last_turn") or {}
        turn_input, cached = normalized_input_tokens(turn), turn.get("cached_input_tokens")
        hit_pct = cache_percent(turn)
        hit_tone = "success" if hit_pct is not None and hit_pct >= 50 else ("info" if hit_pct is not None else "muted")

        gauges = {
            "kind": "grid",
            "columns": 2,
            "gap": "sm",
            "children": [
                {
                    "kind": "box",
                    "direction": "column",
                    "align": "center",
                    "gap": "xs",
                    "key": "panel-ctx-card",
                    "node_style": hero_card_style(padding=(10, 8), radius=10, tone=ctx_tone),
                    "children": [
                        ring_chart(
                            "panel-ctx-ring",
                            ctx_pct,
                            tone_color(ctx_tone),
                            size=68,
                            ring_width=6,
                            value_label=percent_label(ctx_pct) if ctx_pct is not None else compact(used),
                            subtitle="上下文",
                        ),
                        text(f"{compact(used)} / {compact(window)}" if window else "无窗口数据", "caption", "muted"),
                    ],
                },
                {
                    "kind": "box",
                    "direction": "column",
                    "align": "center",
                    "gap": "xs",
                    "key": "panel-cache-card",
                    "node_style": hero_card_style(padding=(10, 8), radius=10),
                    "children": [
                        ring_chart(
                            "panel-cache-ring",
                            hit_pct,
                            tone_color(hit_tone),
                            size=68,
                            ring_width=6,
                            subtitle="缓存",
                        ),
                        text(f"{compact(cached)} / {compact(turn_input)}" if turn_input else "暂无样本", "caption", "muted"),
                    ],
                },
            ],
        }

        sections = [gauges]

        # 性能与累计快照
        metrics = usage.get("last_turn_metrics") or {}
        total = usage.get("session_total") or {}
        ttft, tps = metrics.get("ttft_ms"), metrics.get("output_tps")
        kpi_nodes = []
        if ttft is not None or tps is not None:
            kpi_nodes.append({
                "kind": "box",
                "direction": "column",
                "node_style": kpi_tile_style(padding=(8, 10), radius=8),
                "children": [{"kind": "stat", "label": "首响 TTFT", "value": latency(ttft)}],
            })
            kpi_nodes.append({
                "kind": "box",
                "direction": "column",
                "node_style": kpi_tile_style(padding=(8, 10), radius=8),
                "children": [{"kind": "stat", "label": "净速率",
                              "value": f"{tps:.1f}" if tps is not None else MISSING, "unit": "tok/s"}],
            })
            sections.append({"kind": "grid", "columns": 2, "gap": "sm", "children": kpi_nodes})
        elif total.get("total_tokens") is not None:
            sections.append({
                "kind": "box",
                "direction": "column",
                "node_style": kpi_tile_style(padding=(8, 10), radius=8),
                "children": [key_value(
                    ("累计总计", compact(total.get("total_tokens"))),
                    ("累计输出", compact(total.get("output_tokens"))),
                )],
            })

        # 近 7 天趋势图（原生 bar）
        now = now_ms()
        report_7d = self.ledger.analyze(7, now)
        series_7d = build_recent_day_series(report_7d["days"], now, 7)
        total_7d = sum(val for _, val in series_7d)
        groups_7d = [
            {
                "label": day_key[8:] if len(day_key) >= 10 else day_key,
                "series": [{
                    "value": clamp_bar_value(val),
                    "color": "$accent",
                    "label": f"{day_key} · {compact(val)}",
                }],
            }
            for day_key, val in series_7d
        ]
        trend_children = [
            {
                "kind": "box",
                "direction": "row",
                "align": "center",
                "gap": "xs",
                "children": [
                    text("近 7 天消耗趋势", "label"),
                    {"kind": "spacer", "size": "flex"},
                    text(compact(total_7d), "caption", "muted"),
                ],
            },
            bar_chart("panel-7d-bar", groups_7d, height=88),
        ]
        if total_7d == 0:
            trend_children.append(text("追踪期内暂无新增消耗", "caption", "muted"))
        sections.append({
            "kind": "box",
            "direction": "column",
            "gap": "xs",
            "key": "panel-7d-card",
            "node_style": panel_card_style(padding=(10, 12), radius=10),
            "children": trend_children,
        })

        # 执行器额度窗口纵览
        runner_ids = self._ordered_runner_ids(session)
        if runner_ids:
            sections.append(text("执行器额度窗口", "label"))
            for runner_id in runner_ids:
                name = self.runners.get(runner_id, {}).get("display_name") or runner_id
                sections.append(quota_card_nodes(
                    name,
                    self.accounts.get(runner_id, {}),
                    runner_id,
                ))
        else:
            sections.append(text("暂无执行器", "caption", "muted"))

        sections.append(open_analytics_button("打开全宽深度分析"))
        body = {
            "kind": "scroll",
            "grow": True,
            "key": "right-panel-scroll",
            "children": [{
                "kind": "box",
                "direction": "column",
                "gap": "sm",
                "node_style": {"padding": [12, 12, 16, 12]},
                "children": sections,
            }],
        }
        root = {
            "kind": "box",
            "direction": "column",
            "grow": True,
            "node_style": {"gap": 0},
            "children": [header, {"kind": "divider"}, body],
        }
        notify("ui.render", slot="right_panel", root=root)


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
