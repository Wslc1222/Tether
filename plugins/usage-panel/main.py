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
    Analysis, MISSING, PANEL_WINDOWS, brand, build_recent_day_series, button, cache_rows,
    caption, card, choice, clamp_ratio, compact, daily_bars, grid, kpi, limit_label,
    meter_chart, percent_label, quota_card, quota_tone, reset_caption, ring_chart, row,
    runner_status, text, tone_color,
)


ICONS = {"context": "layers", "cache": "archive", "perf": "clock", "quota": "gauge"}
FOCUS_REQUEST = "initial-focus"
SUMMARY = "usage_summary"
REFRESH = "refresh_accounts"
PANELS = {"quota": "额度", "context": "上下文", "cache": "缓存", "perf": "性能"}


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


def session_detail(page, usage, warn):
    if not any(usage.get(key) for key in ("context", "last_turn", "session_total", "last_turn_metrics")):
        return [dict(kind="empty_state", title="发送首条消息后显示用量统计")]
    turn = usage.get("last_turn") or {}
    total = usage.get("session_total") or {}
    turn_input = normalized_input_tokens(turn)
    if page == "context":
        used, window, percent = context_values(usage)
        remaining = max(0, window - used) if percent is not None else None
        tone = risk(percent, warn)
        return [
            row(ring_chart("ctx-ring", percent, tone_color(tone), size=98, subtitle="占用"),
                dict(kind="column", grow=True, gap="xs", align="start", children=[
                    dict(kind="stat", label="已用 / 窗口总量", value=f"{compact(used)} / {compact(window)}"),
                    dict(kind="badge", label=f"告警阈值 {warn:g}%", tone=tone),
                ]), gap="md", wrap=False),
            grid(2, 110, [kpi("本轮输入", compact(turn_input)), kpi("本轮输出", compact(turn.get("output_tokens"))),
                          kpi("剩余空间", compact(remaining)), kpi("会话累计", compact(total.get("total_tokens")))]),
        ]
    if page == "cache":
        hit = turn.get("cached_input_tokens")
        miss = turn_input - hit if turn_input is not None and hit is not None else None
        overall = cache_percent(total)
        return [
            row(ring_chart("cache-ring", cache_percent(turn), "$accent", size=98, subtitle="命中"),
                dict(kind="box", grow=True, children=[cache_rows(hit, miss, turn.get("cache_write_tokens"))]),
                gap="md", wrap=False),
            meter_chart("cache-overall", [dict(title="累计命中率", color="$accent",
                       value=clamp_ratio((overall or 0) / 100), value_label=percent_label(overall))]),
        ]

    metrics = usage.get("last_turn_metrics") or {}
    if not any(value is not None for value in metrics.values()):
        return [caption("执行器尚未提供本轮性能指标")]
    tps = metrics.get("output_tps")
    calls = metrics.get("tool_calls")
    reasoning, output = metrics.get("reasoning_tokens"), metrics.get("output_tokens")
    ratio = 100 * reasoning / output if reasoning is not None and output else None
    times = [("启动", metrics.get("startup_ms"), "$status.warning"),
             ("净生成", metrics.get("generation_ms"), "$accent"),
             ("工具等待", metrics.get("tool_and_wait_ms"), "$text.secondary")]
    duration = sum(value or 0 for _, value, _ in times)
    segments = [dict(kind="box", height=9, children=[],
                     node_style=dict(width=0, flex_grow=100 * value / duration, bg=color))
                for _, value, color in times if value and duration]
    return [
        grid(2, 110, [kpi("首响 TTFT", latency(metrics.get("ttft_ms"))),
                      kpi("净速率", f"{tps:.1f}" if tps is not None else MISSING, unit="tok/s")]),
        dict(kind="row", key="turn-duration", wrap=False, gap="none", children=segments,
             node_style=dict(height=9, radius=6, bg="$surface.inset", overflow="hidden")),
        dict(kind="row", gap="xs", wrap=False, justify="between",
             children=[caption(f"{label} {latency(value)}") for label, value, _ in times]),
        grid(3, 80, [kpi("工具调用", str(calls) if calls is not None else MISSING, unit="次"),
                     kpi("推理占比", percent_label(ratio)),
                     kpi("单 Token", f"{1000 / tps:.1f}" if tps and tps > 0 else MISSING, unit="ms")]),
        caption("净速率已扣除工具与等待耗时"),
    ]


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
        self.page = "quota"
        self.no_session_page = "quota"
        self.quota_page = self.heat_page = self.runner_page = 0
        self.selected_runner = None
        self.folded = set()
        self.panel_days = 7
        self.signal = None
        self.failed = set()
        self.updated = now_ms()
        self.refresh_requests = {}
        self.refresh_sequence = 0
        self.dialog_id = None
        self.dialog_sequence = 0

    @property
    def current_page(self):
        return self.page if self.focus and self.focus.get("session_id") else self.no_session_page

    def account(self, rid):
        if rid in self.failed:
            return {"state": "error"}
        return self.accounts.get(rid) or {}

    def runner_name(self, rid):
        return self.runners.get(rid, {}).get("display_name") or rid

    def runner_ids(self):
        focus = self.focus or {}
        session = self.sessions.get(focus.get("session_id")) or {}
        relevant = focus.get("runner_ids") or []
        if not relevant and focus.get("view") == "command":
            relevant = [*self.runners, *self.accounts]
        return list(dict.fromkeys(filter(None, [session.get("runner_id"), *relevant])))

    def update_signal(self):
        if self.focus is None:
            return
        values = [(runner_status(self.account(rid))[0], rid) for rid in self.runner_ids()]
        low = min(((v, rid) for v, rid in values if v is not None and v <= 20), default=None)
        signal = None
        if low:
            value, rid = low
            signal = dict(tone=quota_tone(value), tooltip=f"{self.runner_name(rid)} · 最低剩余 {percent_label(value)}")
        if self.signal != signal:
            notify("ui.set_badge", target="header", action_id=SUMMARY, dot=bool(signal), **(signal or {}))
            self.signal = signal

    def updated_label(self):
        if self.refresh_requests:
            return "刷新中…"
        failed = self.failed or any(a.get("state") == "error" for a in self.accounts.values())
        return time.strftime("%H:%M", time.localtime(self.updated / 1000)) + (" 尝试刷新" if failed else " 更新")

    def _refresh_visible_surfaces(self):
        self.render_footer()
        self.update_signal()
        self.render_popover()
        self.render_right_panel()
        self.render_analysis()

    def handle_reply(self, frame):
        request_id = frame["id"]
        if request_id == FOCUS_REQUEST:
            # 新焦点事件可能先于启动查询回执到达。
            if self.focus is None:
                self.handle("app.focus_changed", frame.get("result") or {})
        elif request_id in self.refresh_requests:
            rid = self.refresh_requests.pop(request_id)
            self.updated = now_ms()
            was_failed = rid in self.failed
            if not frame["ok"]:
                self.failed.add(rid)
                notify("app.toast", message="刷新额度失败，请稍后重试", tone="warning")
            else:
                self.failed.discard(rid)
            if was_failed != (rid in self.failed) and rid == self.sessions.get(self.active_session_id, {}).get("runner_id"):
                self.render_footer()
            self.update_signal()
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
            self.updated = max((a.get("updated_at_ms") or 0 for a in self.accounts.values()), default=0) or now_ms()
            request(FOCUS_REQUEST, "app.get_focus_context")
            self.render_footer()
            workspaces = {w["id"]: w["name"] for w in snapshot.get("workspaces", [])}
            self.ledger = Ledger(params.get("data_dir"), self.sessions, self.accounts, workspaces)
            self.analysis = Analysis(int(self.settings.get("default_analysis_days", "7")))
            return
        elif event == "app.focus_changed":
            if self.focus != params:
                self.focus = params
                self.selected_runner = None
                self.quota_page = self.heat_page = self.runner_page = 0
                self.update_signal()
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
            self.update_signal()
            if focused or (self.focus and not self.focus.get("session_id")):
                self.render_popover()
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
            self.updated = max(self.updated, account.get("updated_at_ms") or now_ms())
            self.failed.discard(account["runner_id"])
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
            if action == "panel_days" and payload.get("value") in PANEL_WINDOWS:
                self.panel_days = int(payload["value"])
                self.render_right_panel()
                return
            if action == "fold_runner":
                self.folded.symmetric_difference_update({payload["runner"]})
                self.render_right_panel()
                return
            if action == "quota_runner":
                self.selected_runner = payload.get("runner") or None
                self.quota_page = 0
                self.render_popover()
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
            if action in ("quota_page", "heat_page", "runner_page"):
                delta = payload.get("delta")
                if type(delta) is int:
                    setattr(self, action, max(0, getattr(self, action) + delta))
                    if action == "runner_page":
                        self.selected_runner = None
                        self.quota_page = 0
                    self.render_popover()
                return
            if action in ("open_panel", "set_page"):
                panel = payload.get("panel" if action == "open_panel" else "value")
                if panel not in PANELS:
                    return
                if action == "open_panel" and self.popover_visible and self.current_page == panel:
                    notify("ui.set_popover", open=False, action_id=SUMMARY)
                    return
                self.heat_page = self.quota_page = 0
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

    def render_analysis(self):
        if self.tab_visible:
            notify("ui.render", slot="command_tab", root=self.analysis.render(self))

    def render_footer(self):
        session = self.sessions.get(self.active_session_id) or {}
        usage = session.get("usage") or {}
        account = self.account(session.get("runner_id"))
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
            elif account.get("state") in ("error", "signed_out"):
                status = runner_status(account)[1]
                item("account", f"额度 {status}", "点击查看执行器额度", panel="quota", tone="warning")
        notify("ui.set_status_items", items=items)

    def header(self, runners, *, panel=False, pages=1):
        children = [dict(kind="icon", name="gauge", tone="accent", size=15), text("用量与额度", "label"),
                    dict(kind="spacer", size="flex")]
        if pages > 1:
            quota = self.current_page == "quota"
            page = self.quota_page if quota else self.heat_page
            action = "quota_page" if quota else "heat_page"
            children.extend([
                button(action, "上一页", payload=dict(delta=-1), icon="chevron-left", icon_only=True,
                       tone="ghost", disabled=page == 0),
                caption(f"{page+1}/{pages}"),
                button(action, "下一页", payload=dict(delta=1), icon="chevron-right", icon_only=True,
                       tone="ghost", disabled=page == pages-1),
            ])
        children.extend([
            dict(kind="badge", label="当前会话" if self.focus.get("session_id") else f"{len(runners)} 执行器", tone="muted"),
            button(REFRESH, "刷新额度", icon="refresh-cw", icon_only=True, tone="ghost",
                   tooltip="正在刷新额度…" if self.refresh_requests else "刷新额度", disabled=bool(self.refresh_requests)),
            button("close_right_panel" if panel else "close_panel", "关闭", icon="close", icon_only=True, tone="ghost"),
        ])
        head = row(*children, wrap=False, node_style=dict(
            height=42 if panel else 32, padding=[0, 10] if panel else 0, gap=3, flex_shrink=0))
        head["key"] = "right-panel-header" if panel else "usage-header"
        return head

    def heat(self, section, *, panel=False):
        workspace = self.focus.get("workspace_id")
        sessions = []
        for session in self.sessions.values():
            if not workspace or session.get("workspace_id") != workspace:
                continue
            usage = session.get("usage") or {}
            metrics = usage.get("last_turn_metrics") or {}
            if section == "perf":
                ttft, tps = metrics.get("ttft_ms"), metrics.get("output_tps")
                if ttft is None and tps is None:
                    continue
                sample = (latency(ttft), f"{tps:.1f} tok/s" if tps is not None else MISSING)
            else:
                sample = (context_values(usage)[2] if section == "context"
                          else cache_percent(usage.get("last_turn") or {}))
                if sample is None:
                    continue
            activity = max(session.get("updated_at_ms") or 0, usage.get("updated_at_ms") or 0)
            sessions.append((session.get("status") == "running", activity, session, sample))
        sessions.sort(key=lambda item: item[:2], reverse=True)
        pages = max(1, (len(sessions)+3)//4)
        if not panel:
            self.heat_page = min(self.heat_page, pages-1)
            sessions = sessions[self.heat_page*4:self.heat_page*4+4]
        title = {"context": "当前工作区上下文热度", "cache": "活跃会话 · 本轮缓存命中率",
                 "perf": "活跃会话 · 首响与净速率"}[section]
        rows = [text(title, "label")]
        for _, _, session, sample in sessions:
            name = session.get("title") or "未命名会话"
            if section == "perf":
                content = row(dict(kind="box", grow=True, children=[text(name, "caption")]),
                              caption(sample[0]), text(sample[1], "label"), wrap=False)
            else:
                tone = risk(sample, self.settings.get("warn_context_percent", 80)) if section == "context" else "accent"
                content = meter_chart(f"heat-{session['id']}", [dict(title=name, value=clamp_ratio(sample/100),
                                      value_label=percent_label(sample), color=tone_color(tone))])
            rows.append(dict(kind="box", action_id="analysis_session", payload=dict(session_id=session["id"]),
                             tooltip=name, node_style=dict(hover=dict(bg="$surface.soft"), radius=6), children=[content]))
        if not sessions:
            rows.append(dict(kind="empty_state", title="当前工作区暂无相关会话采样" if workspace else "请选择工作区"))
        return card(*rows, key="session-heat"), pages

    def render_popover(self):
        if not self.popover_visible or self.focus is None:
            return
        runners = self.runner_ids()
        section = self.current_page
        pages = 1
        if section == "quota" and runners:
            if self.selected_runner not in runners:
                self.selected_runner = None
            primary = self.selected_runner or runners[0]
            account = self.account(primary)
            limits = account.get("limits") if account.get("state") == "ok" else []
            pages = max(1, (len(limits)+2)//3)
            self.quota_page = min(self.quota_page, pages-1)
            # 矮窗内最多两行摘要，执行器较多时在筛选行切换候选组。
            others = runners[1:]
            last = max(0, (len(others)-1)//2)
            self.runner_page = min(self.runner_page, last)
            visible = others[self.runner_page*2:self.runner_page*2+2]
            chips = []
            for rid in ["", runners[0], *visible]:
                selected = (self.selected_runner or "") == rid
                name = self.runner_name(rid) if rid else "全部"
                label = [text(name, "caption", "accent" if selected else "neutral")]
                if rid:
                    low, _ = runner_status(self.account(rid))
                    label.insert(0, dict(kind="dot", tone=quota_tone(low), size=6))
                chips.append(dict(kind="box", direction="row", align="center", gap="xs", height=24,
                                  fit_content=True, tooltip=name, action_id="quota_runner", payload=dict(runner=rid),
                                  node_style=dict(padding=[0, 6], radius=12, bg="$tint.selected" if selected else "$surface.soft",
                                                  border_width=int(selected), border_color="$border.highlight",
                                                  hover=dict(bg="$tint.soft")), children=label))
            if last:
                chips.append(button("runner_page", "切换执行器", icon="chevron-right", icon_only=True,
                                    tone="ghost", payload=dict(delta=1 if self.runner_page < last else -last)))
            content = [dict(kind="row", gap="xs", wrap=False, justify="between", align="center", children=chips),
                       quota_card(primary, self.runner_name(primary), account, "quota", page=self.quota_page)]
            if not self.selected_runner:
                for rid in visible:
                    low, status = runner_status(self.account(rid))
                    label = f"最低剩余 {percent_label(low)}" if low is not None else status
                    content.append(dict(kind="box", direction="row", align="center", gap="xs", height=31,
                                        action_id="quota_runner", payload=dict(runner=rid),
                                        node_style=dict(padding=[0, 8], bg="$surface.soft", radius=8,
                                                        hover=dict(bg="$tint.soft")), children=[
                        brand(rid, 15), text(self.runner_name(rid), "caption"), dict(kind="spacer", size="flex"),
                        dict(kind="badge", label=label, tone=quota_tone(low)),
                        dict(kind="icon", name="chevron-right", size=12),
                    ]))
        elif section == "quota":
            content = [dict(kind="empty_state", title="当前视图暂无关联执行器")]
        elif self.focus.get("session_id"):
            session = self.sessions.get(self.focus["session_id"]) or {}
            content = session_detail(section, session.get("usage") or {}, self.settings.get("warn_context_percent", 80))
        else:
            heat, pages = self.heat(section)
            content = [heat]
        tabs = choice("set_page", PANELS, section)
        tabs.update(key="usage-pages", full_width=True)
        root = dict(kind="box", gap="none", node_style=dict(gap=6), children=[
            self.header(runners, pages=pages), dict(kind="divider"), tabs, *content, caption(self.updated_label()),
        ])
        notify("ui.render", slot="popover", root=root)

    def render_right_panel(self):
        if not self.panel_visible or self.focus is None:
            return
        runners = self.runner_ids()
        now = now_ms()
        samples = self.ledger.analyze_account_deltas(self.panel_days, now)
        spacer = dict(kind="spacer", size="flex")
        body = [row(text("执行器套餐额度", "label"), spacer,
                    choice("panel_days", PANEL_WINDOWS, str(self.panel_days)), gap="xs")]
        for rid in runners:
            body.append(quota_card(rid, self.runner_name(rid), self.account(rid), "panel", samples, rid in self.folded))
        if not runners:
            body.append(caption("当前视图暂无关联执行器"))
        body.append(caption(self.updated_label()))
        if self.focus.get("session_id"):
            session = self.sessions.get(self.focus["session_id"]) or {}
            usage = session.get("usage") or {}
            used, _, percent = context_values(usage)
            metrics = usage.get("last_turn_metrics") or {}
            tps = metrics.get("output_tps")
            gauges = [
                ring_chart("panel-ctx-ring", percent, tone_color(risk(percent, self.settings.get("warn_context_percent", 80))),
                           size=96, value_label=percent_label(percent) if percent is not None else compact(used), subtitle="上下文占用"),
                ring_chart("panel-cache-ring", cache_percent(usage.get("last_turn") or {}), "$accent",
                           size=96, subtitle="缓存命中率"),
            ]
            body.append(card(text("当前会话脉搏", "label"),
                             grid(2, 105, [dict(kind="box", align="center", children=[gauge]) for gauge in gauges]),
                             grid(3, 80, [kpi("TTFT", latency(metrics.get("ttft_ms"))),
                                          kpi("净速率", f"{tps:.1f}" if tps is not None else MISSING, unit="tok/s"),
                                          kpi("累计 Token", compact((usage.get("session_total") or {}).get("total_tokens")))])))
        else:
            body.append(self.heat("context", panel=True)[0])
        week = build_recent_day_series(self.ledger.analyze(7, now)["days"], now)
        total = sum(n for _, n in week)
        body.append(card(row(text("近 7 天消耗", "label"), spacer, caption(f"全局 {compact(total)} · 日均 {compact(round(total/7))}")),
                         daily_bars("panel-7d-bar", week)))
        notify("ui.render", slot="right_panel", root=dict(kind="box", grow=True, node_style=dict(gap=0), children=[
            self.header(runners, panel=True), dict(kind="divider"),
            dict(kind="scroll", grow=True, children=[dict(kind="box", gap="md",
                 node_style=dict(padding=[12, 12, 16, 12], flex_shrink=0), children=body)]),
        ]))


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
