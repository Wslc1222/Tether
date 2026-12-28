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
    Analysis, MISSING, brand, button, caption, card, clamp_ratio, compact, grid,
    icon_well, kpi, limit_label, meter_chart, percent_label, quota_meter_items,
    quota_tone, reset_caption, ring_chart, row, runner_status, text, tone_color,
)


ICONS = {"context": "layers", "cache": "archive", "perf": "clock", "quota": "gauge"}
FOCUS_REQUEST = "initial-focus"
SUMMARY = "usage_summary"
REFRESH = "refresh_accounts"
CARD_MAX_RUNNERS = 3
CARD_MAX_LIMITS = 2
CARD_MAX_HEAT = 3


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


class UsagePanel:
    def __init__(self):
        # 输入区只跟随指挥台，浮卡只读取当前业务焦点；已移除 right_panel，仅保留浮卡与全屏账本。
        self.active_session_id = None
        self.focus = None
        self.sessions = {}
        self.runners = {}
        self.accounts = {}
        self.settings = {}
        self.popover_visible = False
        self.tab_visible = False
        self.active_surface_mode = None
        self.selected_runner = None
        self.signal = None
        self.failed = set()
        self.updated = now_ms()
        self.refresh_requests = {}
        self.refresh_sequence = 0
        self.dialog_id = None
        self.dialog_sequence = 0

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
                self.update_signal()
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
            self.update_signal()
            if focused or (self.focus and not self.focus.get("session_id")):
                self.render_popover()
            self.render_analysis()
            return
        elif event == "core.workspace_changed":
            self.ledger.workspaces = {w["id"]: w["name"] for w in params["workspaces"]}
            self.render_popover()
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
            if mode not in ("card", "tab"):
                return
            if visible:
                self.active_surface_mode = mode
                if mode == "card":
                    if not self.popover_visible:
                        self.popover_visible = True
                        if self.focus is not None:
                            self.render_footer()
                    self.render_popover()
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
            elif slot == "popover" and visible != self.popover_visible:
                self.popover_visible = visible
                if self.focus is not None:
                    self.render_footer()
                self.render_popover()
            return
        elif event == "ui.action":
            action = params["action_id"]
            payload = params.get("payload") or {}
            if action == "quota_runner":
                runner = payload.get("runner")
                if runner in self.runner_ids():
                    self.selected_runner = runner
                else:
                    self.selected_runner = None
                self.render_popover()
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
            if action == "open_panel":
                notify("ui.set_popover", open=not self.popover_visible, action_id=SUMMARY)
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
                    "active": self.popover_visible,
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

    def _hero_pulse_card(self):
        session_id = self.focus.get("session_id")
        warn = self.settings.get("warn_context_percent", 80)
        if session_id:
            session = self.sessions.get(session_id) or {}
            usage = session.get("usage") or {}
            if not any(usage.get(key) for key in ("context", "last_turn", "session_total", "last_turn_metrics")):
                return card(
                    dict(kind="empty_state", title="发送首条消息后显示用量统计"),
                    key="usage-hero-pulse",
                    node_style=dict(padding=[10, 12], gap=6),
                )
            used, window, ctx_pct = context_values(usage)
            ctx_tone = risk(ctx_pct, warn)
            ctx_value = percent_label(ctx_pct) if ctx_pct is not None else compact(used)
            turn = usage.get("last_turn") or {}
            cache_pct = cache_percent(turn)
            cache_color = "$status.ok" if cache_pct is not None else "$text.secondary"
            metrics = usage.get("last_turn_metrics") or {}
            tps = metrics.get("output_tps")
            total_tokens = (usage.get("session_total") or {}).get("total_tokens")
            rings = row(
                dict(kind="box", grow=True, align="center", children=[
                    ring_chart("ctx-ring", ctx_pct, tone_color(ctx_tone),
                               size=68, ring_width=7, value_label=ctx_value, subtitle="上下文"),
                ]),
                dict(kind="box", grow=True, align="center", children=[
                    ring_chart("cache-ring", cache_pct, cache_color,
                               size=68, ring_width=7, subtitle="缓存命中"),
                ]),
                wrap=False,
                gap="sm",
            )
            stats = grid(3, 72, [
                kpi("TTFT", latency(metrics.get("ttft_ms")), soft=True),
                kpi("净速率", f"{tps:.0f}" if tps is not None else MISSING,
                    unit="t/s" if tps is not None else None, soft=True),
                kpi("累计", compact(total_tokens), soft=True),
            ])
            return card(rings, stats, key="usage-hero-pulse",
                        node_style=dict(padding=[8, 12], gap=6))

        workspace = self.focus.get("workspace_id")
        if not workspace:
            return card(
                dict(kind="empty_state", title="选择会话或工作区以查看实时脉搏"),
                key="usage-hero-pulse",
                node_style=dict(padding=[10, 12], gap=6),
            )

        sessions = []
        for session in self.sessions.values():
            if session.get("workspace_id") != workspace:
                continue
            usage = session.get("usage") or {}
            sample = context_values(usage)[2]
            if sample is None:
                continue
            activity = max(session.get("updated_at_ms") or 0, usage.get("updated_at_ms") or 0)
            sessions.append((session.get("status") == "running", activity, session, sample))
        sessions.sort(key=lambda item: item[:2], reverse=True)
        rows = [row(text("工作区活跃会话", "label"), dict(kind="spacer", size="flex"),
                    caption("上下文占用"), wrap=False, gap="xs")]
        if not sessions:
            rows.append(dict(kind="empty_state", title="当前工作区暂无相关会话采样"))
        else:
            for _, _, session, sample in sessions[:CARD_MAX_HEAT]:
                name = session.get("title") or "未命名会话"
                tone = risk(sample, warn)
                rows.append(dict(
                    kind="box",
                    action_id="analysis_session",
                    payload=dict(session_id=session["id"]),
                    tooltip=name,
                    node_style=dict(hover=dict(bg="$tint.soft"), radius=7, padding=[1, 2]),
                    children=[meter_chart(f"heat-{session['id']}", [dict(
                        title=name, value=clamp_ratio(sample / 100),
                        value_label=percent_label(sample), color=tone_color(tone),
                    )], compact=True)],
                ))
        return card(*rows, key="usage-hero-pulse", node_style=dict(padding=[9, 12], gap=5))

    def _quota_pulse_card(self, runners):
        if not runners:
            return card(
                dict(kind="empty_state", title="当前视图暂无关联执行器"),
                key="usage-quota-card",
                node_style=dict(padding=[10, 12], gap=6),
            )
        if self.selected_runner not in runners:
            self.selected_runner = runners[0]
        primary = self.selected_runner
        account = self.account(primary)
        low, status = runner_status(account)
        plan = (account.get("plan") or {}).get("label")

        chips = []
        for rid in runners[:CARD_MAX_RUNNERS]:
            selected = rid == primary
            name = self.runner_name(rid)
            dot_low, _ = runner_status(self.account(rid))
            chips.append(dict(
                kind="box",
                direction="row",
                align="center",
                gap="xs",
                height=22,
                fit_content=True,
                tooltip=name,
                action_id="quota_runner",
                payload=dict(runner=rid),
                node_style=dict(
                    padding=[0, 7],
                    radius=999,
                    bg="$tint.selected" if selected else "$surface.soft",
                    border_width=1 if selected else 0,
                    border_color="$border.hairline",
                    hover=dict(bg="$tint.soft"),
                ),
                children=[
                    dict(kind="dot", tone=quota_tone(dot_low), size=6),
                    text(name, "caption", "accent" if selected else "neutral"),
                ],
            ))
        top_children = [*chips, dict(kind="spacer", size="flex")]
        if plan:
            top_children.append(caption(plan))
        else:
            top_children.append(dict(kind="badge", label=status, tone=quota_tone(low)))
        children = [row(*top_children, wrap=False, gap="xs")]

        limits = account.get("limits") if account.get("state") == "ok" else None
        if not limits:
            message = {"未登录": "请在执行器中登录后刷新额度",
                       "刷新失败": "无法获取套餐额度，请稍后刷新",
                       "不支持": "该执行器暂不支持额度查询"}.get(status, "暂无额度数据")
            children.append(caption(message))
        else:
            shown = quota_meter_items(limits[:CARD_MAX_LIMITS])
            children.append(meter_chart(f"quota-meter-{primary}", shown, compact=True))

        others = [rid for rid in runners if rid != primary]
        if others:
            summary_items = []
            for rid in others[:2]:
                other_low, other_status = runner_status(self.account(rid))
                label = percent_label(other_low) if other_low is not None else other_status
                summary_items.append(dict(
                    kind="box",
                    direction="row",
                    align="center",
                    gap="xs",
                    height=22,
                    grow=True,
                    action_id="quota_runner",
                    payload=dict(runner=rid),
                    tooltip=f"{self.runner_name(rid)} · {label}",
                    node_style=dict(padding=[0, 6], bg="$surface.soft", radius=8,
                                    hover=dict(bg="$tint.soft")),
                    children=[
                        brand(rid, 13),
                        text(self.runner_name(rid), "caption"),
                        dict(kind="spacer", size="flex"),
                        text(label, "caption", quota_tone(other_low)),
                    ],
                ))
            children.append(row(*summary_items, wrap=False, gap="xs"))

        return card(*children, key=f"quota-card-{primary}",
                    node_style=dict(padding=[8, 11], gap=5))

    def render_popover(self):
        if not self.popover_visible or self.focus is None:
            return
        runners = self.runner_ids()
        session = self.sessions.get(self.focus.get("session_id")) or {}
        subtitle = session.get("model") or (f"{len(runners)} 执行器" if runners else "实时采样")
        header = row(
            icon_well("gauge", size=15, box_size=30, radius=10),
            dict(kind="column", gap="none", children=[
                text("用量与额度", "label"),
                caption(subtitle),
            ]),
            dict(kind="spacer", size="flex"),
            button(REFRESH, "刷新额度", icon="refresh-cw", icon_only=True, tone="ghost",
                   tooltip="正在刷新额度…" if self.refresh_requests else "刷新额度",
                   disabled=bool(self.refresh_requests)),
            button("close_panel", "关闭", icon="close", icon_only=True, tone="ghost"),
            wrap=False,
            node_style=dict(height=34, gap=6, flex_shrink=0),
        )
        header["key"] = "usage-header"

        root = dict(kind="box", gap="none", node_style=dict(gap=6), children=[
            header,
            self._hero_pulse_card(),
            self._quota_pulse_card(runners),
            caption(self.updated_label()),
        ])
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
