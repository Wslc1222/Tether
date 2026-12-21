"""分析标签页和浮卡共用的声明式 GPUI 组件。"""

import math
import time

from ledger import DAY, now_ms, remaining_percent


MISSING = "—"
GENERIC_LIMIT_LABELS = {"主要额度", "次要额度", "额度窗口"}


def compact(tokens):
    if tokens is None:
        return MISSING
    for divisor, suffix in ((1_000_000_000, "B"), (1_000_000, "M"), (1_000, "k")):
        if tokens >= divisor:
            return f"{tokens / divisor:.1f}".rstrip("0").rstrip(".") + suffix
    return str(tokens)


def text(value, style="body", tone=None):
    return {"kind": "text", "value": value, "style": style, "tone": tone, "max_lines": 1}


def percent_label(percent):
    return f"{percent:.0f}%" if percent is not None else MISSING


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
    if minutes and " · " not in label:
        return f"{label} · {duration(minutes)}"
    return label or "额度窗口"


def quota_tone(remaining):
    if remaining is None:
        return "muted"
    if remaining <= 5:
        return "danger"
    return "warning" if remaining <= 20 else "info"


def reset_caption(limit):
    resets = limit.get("resets_at_ms")
    if resets is None:
        return "未计时" if remaining_percent(limit) == 100 else "重置时间未知"
    minutes = math.ceil((resets - time.time() * 1000) / 60_000)
    if minutes <= 0:
        return "已到重置时间"
    hours, minutes = divmod(minutes, 60)
    days, hours = divmod(hours, 24)
    parts = [(days, "d"), (hours, "h"), (minutes if not days else 0, "m")]
    return "".join(f"{v}{unit}" for v, unit in parts if v) + " 后重置"


WINDOWS = {"1": "近 24 小时", "3": "近 3 天", "7": "近 7 天", "14": "近 14 天",
           "30": "近 30 天", "0": "全部"}
MODES = {"delta": "近 N 天增量", "cumulative": "全部存量累计"}
SOURCES = {"*": "全部来源", "local": "本地创建", "bot": "Bot 创建", "participated": "含 Bot 参与"}
DIMENSIONS = {"model": "按模型", "workspace_id": "按工作区", "runner_id": "按执行器", "origin_type": "按来源"}
SORTS = {"total_tokens": "总消耗", "uncached": "未命中输入", "output_tokens": "输出", "activity": "最近活跃"}


def row(*children):
    return dict(kind="box", direction="row", align="center", gap="sm", wrap=True, children=list(children))


def card(*children, **attrs):
    return dict(kind="box", direction="column", gap="sm", padding="md", radius="md",
                surface="inset", children=list(children), **attrs)


def grid(columns, width, children):
    return dict(kind="grid", columns=columns, min_column_width=width, gap="sm", children=children)


def caption(value):
    return text(value, "caption", "muted")


def button(action, label, **attrs):
    return dict(kind="button", action_id=action, label=label, size="sm", **attrs)


def choice(name, options, selected):
    return dict(kind="segmented", key=name, action_id=name, selected=selected,
                options=[dict(value=k, label=v) for k, v in options.items()])


def progress(label, value, scale, **attrs):
    if value is None:
        detail = attrs.get("caption")
        return caption(f"{label} · 未提供总量" + (f" · {detail}" if detail else ""))
    return dict(kind="progress", label=label, variant="bar", value=max(0., min(1., value / (scale or 1))),
                value_label=compact(value), **attrs)


def stamp(ms):
    return time.strftime("%Y-%m-%d %H:%M", time.localtime(ms / 1000))


def details(item):
    return f"未命中输入 {compact(item['uncached'])} · 缓存命中率 {percent_label(item['hit_rate'])}"


class Analysis:
    def __init__(self, days):
        self.days = days
        self.custom = False
        self.mode = "delta"
        self.runner = self.workspace = self.source = "*"
        self.dimension = "model"
        self.sort = "total_tokens"
        self.open_filter = None
        self.pages = {"ranking": 0, "daily": 0, "breakdown": 0, "filters": 0}

    def change(self, action, payload):
        value = payload.get("value")
        if action == "analysis_filter" and value in ("analysis_runner", "analysis_workspace", "analysis_source"):
            self.open_filter = None if value == self.open_filter else value
            self.pages["filters"] = 0
            return True
        if action == "analysis_page" and payload.get("section") in self.pages:
            self.pages[payload["section"]] = max(0, int(value))
            return True
        if action == "analysis_days" and value in WINDOWS:
            self.days, self.custom = int(value), False
        elif action == "custom_days":
            self.days, self.custom = value, True
        elif action == "analysis_mode" and value in MODES:
            self.mode = value
        elif action == "analysis_runner":
            self.runner = value
        elif action == "analysis_workspace":
            self.workspace = value
        elif action == "analysis_source" and value in SOURCES:
            self.source = value
        elif action == "analysis_dimension" and value in DIMENSIONS:
            self.dimension = value
        elif action == "analysis_sort" and value in SORTS:
            self.sort = value
        else:
            return False
        self.open_filter = None
        self.pages = dict.fromkeys(self.pages, 0)
        return True

    def page(self, section, items, size):
        last = max(0, (len(items) - 1) // size)
        index = self.pages[section] = min(last, self.pages[section])
        controls = []
        if last:
            controls.append(row(
                button("analysis_page", "上一页", payload=dict(section=section, value=index-1), disabled=index == 0),
                caption(f"{index+1} / {last+1}"),
                button("analysis_page", "下一页", payload=dict(section=section, value=index+1), disabled=index == last)))
        return items[index*size:(index+1)*size], controls

    def render(self, panel):
        ledger = panel.ledger
        now = now_ms()
        cumulative = self.mode == "cumulative"
        days = 0 if cumulative else self.days
        report = ledger.analyze(days, now, cumulative=cumulative, dimension=self.dimension, sort=self.sort,
                                runner=None if self.runner == "*" else self.runner,
                                workspace=None if self.workspace == "*" else self.workspace, source=self.source)
        comparisons = ledger.analyze_account_deltas(days, now)
        runners = {r: r for r in report["runners"]}
        runners.update({r: v.get("display_name") or r for r, v in panel.runners.items()})
        workspaces = {k: v or k for k, v in report["workspaces"].items()}
        workspaces.update(ledger.workspaces)
        header = [row(text("会话用量与额度分析", "heading"), choice("analysis_mode", MODES, self.mode),
                      caption(f"追踪始于 {stamp(ledger.tracking_started_at_ms)}"),
                      button("refresh_accounts", "刷新额度", icon="refresh-cw", disabled=bool(panel.refresh_requests)))]
        if ledger.degraded_reason:
            header.append(dict(kind="alert", message=ledger.degraded_reason, tone="warning"))
        if not cumulative:
            header.append(row(choice("analysis_days", WINDOWS, None if self.custom else str(days)),
                              button("analysis_custom", f"自定义 · {days}天" if self.custom else "自定义天数",
                                     tone="primary" if self.custom else "ghost")))
        # 在标签页内展开，避开 select 和 button.menu_items 共用的弹出菜单。
        filters = {
            "analysis_runner": ({"*": "全部执行器", **runners}, self.runner),
            "analysis_workspace": ({"*": "全部工作区", **workspaces}, self.workspace),
            "analysis_source": (SOURCES, self.source),
        }
        header.append(grid(3, 150, [
            button("analysis_filter", options.get(selected, selected), key=action,
                   payload={"value": action}, full_width=True,
                   icon="close" if action == self.open_filter else "chevron-down",
                   tone="secondary" if action == self.open_filter else "outline")
            for action, (options, selected) in filters.items()
        ]))
        if self.open_filter:
            options, selected = filters[self.open_filter]
            items, controls = self.page("filters", list(options.items()), 6)
            header.append(grid(3, 150, [
                button(self.open_filter, label, payload={"value": value}, full_width=True,
                       tone="primary" if value == selected else "ghost")
                for value, label in items
            ]))
            header.extend(controls)

        stats = [("总 Token", compact(report["total_tokens"]), "含首采基线" if cumulative else "追踪期内新增"),
                 ("未命中输入", compact(report["uncached"]), "仅统计输入和命中均已知的样本"),
                 ("缓存命中率", percent_label(report["hit_rate"]), f"缓存写入 {compact(report['cache_write_tokens'])}"),
                 ("输出 Token", compact(report["output_tokens"]), f"推理 Token {compact(report['reasoning_tokens'])}")]
        body = [grid(4, 180, [dict(kind="stat", label=k, value=v, hint=h) for k, v, h in stats])]
        if report["has_cross_window_catchup"]:
            body.append(dict(kind="alert", tone="warning",
                             message=f"总量含跨窗口离线补差 {compact(report['catchup_tokens'])} Token，属于估算，未计入每日分布。"))
        if not report["samples"]:
            body.append(dict(kind="empty_state", title="当前筛选范围暂无累计用量" if cumulative else "所选时间范围暂无新增用量"))
            if not cumulative and report["has_baseline"]:
                body.append(button("analysis_mode", "查看存量历史累计", payload={"value": "cumulative"}))

        quotas = []
        for runner, account in panel.accounts.items():
            if self.runner not in ("*", runner):
                continue
            plan = (account.get("plan") or {}).get("label")
            title = runners.get(runner, runner) + (f" · {plan}" if plan else "")
            if account["state"] != "ok" or not account.get("limits"):
                quotas.append(card(text(title, "label"), caption("暂无可用额度数据")))
                continue
            for limit in account["limits"]:
                remaining = remaining_percent(limit)
                sample = comparisons.get((runner, limit.get("id") or limit.get("label") or "", limit.get("window_minutes")))
                nodes = [text(title, "label")]
                if remaining is None:
                    nodes.append(caption(limit_label(limit) + " · 剩余额度未知"))
                else:
                    nodes.append(dict(kind="progress", variant="bar", label=limit_label(limit),
                                      value=remaining/100, value_label=percent_label(remaining),
                                      tone=quota_tone(remaining), caption=reset_caption(limit)))
                if sample:
                    nodes.extend([text(sample["label"], "label"),
                                  caption(f"采样 {stamp(sample['sample_start_ms'])} 至 {stamp(sample['sample_end_ms'])}")])
                else:
                    nodes.append(caption("所选范围暂无采样"))
                quotas.append(card(*nodes))
        body.extend([text("执行器全局套餐额度观测", "title"),
                     caption("执行器全局额度，不按工作区/来源拆分，不归因单会话 · " +
                             ("所选范围超过保留期，仅展示近 90 天采样" if not days or days > 90 else "最长保留 90 天采样")),
                     grid(2, 300, quotas) if quotas else caption("暂无额度快照")])

        daily, controls = self.page("daily", report["days"], 14)
        peak = max((d["total_tokens"] or 0 for d in report["days"]), default=0)
        bars = [progress(d["day_key"], d["total_tokens"], peak) for d in daily]
        note = "按本地日期统计，近 24 小时可跨两个自然日" if days == 1 else "按本地日期统计，仅展示有增量的日期"
        if cumulative:
            note = "仅展示追踪期增量，首采基线无法按日分配"
        left = card(text("每日消耗分布", "title"), caption(note), *(bars or [caption("暂无每日增量")]), *controls)
        groups, controls = self.page("breakdown", report["groups"], 14)
        labels = {"workspace_id": workspaces, "runner_id": runners, "origin_type": SOURCES}.get(self.dimension, {})
        bars = [progress(labels.get(g["name"], g["name"] or "未知"), g["total_tokens"],
                         report["total_tokens"], caption=details(g)) for g in groups]
        right = card(text("维度拆解", "title"), choice("analysis_dimension", DIMENSIONS, self.dimension),
                     *(bars or [caption("暂无数据")]), *controls)
        body.extend([grid(2, 340, [left, right]),
                     row(text("高消耗会话排行", "title"), choice("analysis_sort", SORTS, self.sort))])
        sessions, controls = self.page("ranking", report["sessions"], 20)
        for item in sessions:
            deleted = item["deleted"]
            title = item["title"] or "未命名会话"
            badges = [runners.get(item["runner_id"]), item["model"], workspaces.get(item["workspace_id"]),
                      SOURCES.get(item["origin_type"])]
            heading = (dict(kind="badge", label="已删除会话", tone="muted") if deleted
                       else text(title, "label"))
            activity = MISSING
            if item["activity"] is not None:
                age = max(0, now - item["activity"])
                activity = (f"{age//DAY} 天前" if age >= DAY else f"{age//3600000} 小时前" if age >= 3600000
                            else f"{age//60000} 分钟前" if age >= 60000 else "刚刚")
            action = {} if deleted else dict(action_id="analysis_session", payload={"session_id": item["session_id"]})
            body.append(card(row(heading,
                                 *(dict(kind="badge", label=b, tone="muted") for b in badges if b)),
                             caption(f"总 Token {compact(item['total_tokens'])} · {details(item)} · 输出 {compact(item['output_tokens'])} · {activity}"),
                             **action))
        body.extend(controls)
        content = dict(kind="box", direction="column", max_width=1120, gap="md", children=body)
        scroll = dict(kind="scroll", grow=True, key="analysis-scroll", children=[
            dict(kind="box", direction="column", align="center", children=[content])])
        return dict(kind="box", direction="column", grow=True, gap="sm", children=[*header, scroll])
