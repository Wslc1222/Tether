"""分析标签页、右侧面板和浮卡共用的声明式 GPUI 组件。"""

import math
import time

from ledger import DAY, now_ms, remaining_percent


MISSING = "—"
GENERIC_LIMIT_LABELS = {"主要额度", "次要额度", "额度窗口"}
CHART_LIMIT = 1_000_000_000.0
SERIES_TOKENS = ("$accent", "$status.ok", "$status.warning", "$text.secondary")


def clamp_ratio(value):
    if value is None:
        return 0.0
    try:
        num = float(value)
    except (TypeError, ValueError):
        return 0.0
    if not math.isfinite(num):
        return 0.0
    return max(0.0, min(1.0, num))


def clamp_bar_value(value):
    if value is None:
        return 0.0
    try:
        num = float(value)
    except (TypeError, ValueError):
        return 0.0
    if not math.isfinite(num):
        return 0.0
    return max(0.0, min(CHART_LIMIT, num))


def clamp_spark_point(value):
    if value is None:
        return 0.0
    try:
        num = float(value)
    except (TypeError, ValueError):
        return 0.0
    if not math.isfinite(num):
        return 0.0
    return max(-CHART_LIMIT, min(CHART_LIMIT, num))


def tone_color(tone):
    return {
        "danger": "$status.error",
        "warning": "$status.warning",
        "success": "$status.ok",
        "info": "$accent",
        "accent": "$accent",
        "muted": "$text.secondary",
    }.get(tone, "$accent")


def hero_card_style(*, padding=(10, 12), radius=12, tone=None, interactive=False):
    border_color = tone_color(tone) if tone in ("warning", "danger") else "$border.hairline"
    hover = {"elevation": "raised", "border_color": "$border.highlight"}
    if interactive:
        hover["translate_y"] = -1
    return {
        "padding": list(padding) if isinstance(padding, tuple) else padding,
        "radius": radius,
        "gradient": {"from": "$surface.island", "to": "$tint.soft", "angle_deg": 135},
        "border_color": border_color,
        "border_width": 1,
        "elevation": "card",
        "inner_highlight": True,
        "hover": hover,
        "transition": {"duration": "normal", "easing": "ease"},
    }


def panel_card_style(*, padding=10, radius=10, tone=None, elevated=False, interactive=False):
    border_color = tone_color(tone) if tone in ("warning", "danger") else "$border.hairline"
    to_color = "$tint.soft" if tone in ("warning", "danger") else "$surface.elevated"
    hover = {"border_color": "$border.highlight"}
    if interactive:
        hover["elevation"] = "raised"
        hover["translate_y"] = -1
    return {
        "padding": list(padding) if isinstance(padding, tuple) else padding,
        "radius": radius,
        "gradient": {"from": "$surface.island", "to": to_color, "angle_deg": 180},
        "border_color": border_color,
        "border_width": 1,
        "elevation": "raised" if elevated else "card",
        "inner_highlight": True,
        "hover": hover,
        "transition": {"duration": "fast", "easing": "ease"},
    }


def kpi_tile_style(*, padding=(8, 10), radius=8, tone=None, interactive=False):
    border_color = tone_color(tone) if tone in ("warning", "danger") else "$border.hairline"
    hover = {"border_color": "$border.highlight"}
    if interactive:
        hover["elevation"] = "raised"
        hover["translate_y"] = -1
    return {
        "padding": list(padding) if isinstance(padding, tuple) else padding,
        "radius": radius,
        "bg": "$surface.elevated",
        "border_color": border_color,
        "border_width": 1,
        "elevation": "card",
        "inner_highlight": True,
        "hover": hover,
        "transition": {"duration": "fast", "easing": "ease"},
    }


def action_button_style(*, radius=8):
    return {
        "radius": radius,
        "bg": "$surface.elevated",
        "border_color": "$border.hairline",
        "border_width": 1,
        "inner_highlight": True,
        "hover": {"bg": "$tint.soft", "border_color": "$border.highlight"},
        "active": {"translate_y": 1},
        "transition": {"duration": "fast", "easing": "ease"},
    }


def short_label(value, max_width=10):
    text_val = (value or "").strip() or "未知"
    width = 0
    for index, char in enumerate(text_val):
        width += 1 if char.isascii() else 2
        if width > max_width:
            return text_val[:max(1, index - 1)] + "…"
    return text_val


def compact(tokens):
    if tokens is None:
        return MISSING
    for divisor, suffix in ((1_000_000_000, "B"), (1_000_000, "M"), (1_000, "k")):
        if tokens >= divisor:
            return f"{tokens / divisor:.1f}".rstrip("0").rstrip(".") + suffix
    return str(tokens)


def text(value, style="body", tone=None, node_style=None):
    node = {"kind": "text", "value": value, "style": style, "tone": tone, "max_lines": 1}
    if node_style:
        node["node_style"] = node_style
    return node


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


def ring_chart(key, percent, color, *, size=76, ring_width=7, value_label=None, subtitle=None):
    node = {
        "kind": "chart",
        "variant": "ring",
        "key": key,
        "value": clamp_ratio(None if percent is None else percent / 100.0),
        "color": color,
        "size": size,
        "ring_width": ring_width,
        "value_label": percent_label(percent) if value_label is None else value_label,
    }
    if subtitle is not None:
        node["subtitle"] = subtitle
    return node


def meter_chart(key, items, *, compact=False):
    node = {
        "kind": "chart",
        "variant": "meter",
        "key": key,
        "items": items,
    }
    if compact:
        node["node_style"] = {"gap": 4}
    return node


def bar_chart(key, groups, *, height=112, stacked=False):
    return {
        "kind": "chart",
        "variant": "bar",
        "key": key,
        "height": height,
        "stacked": stacked,
        "groups": groups,
    }


def sparkline_chart(key, points, *, color="$accent", height=52, area=True):
    cleaned = [clamp_spark_point(p) for p in points][:256]
    if len(cleaned) == 1:
        cleaned = [0.0, cleaned[0]]
    elif not cleaned:
        cleaned = [0.0, 0.0]
    return {
        "kind": "chart",
        "variant": "sparkline",
        "key": key,
        "points": cleaned,
        "color": color,
        "height": height,
        "area": area,
    }


def build_recent_day_series(days_rows, now, count=7):
    by_day = {row["day_key"]: (row["total_tokens"] or 0) for row in days_rows if row["day_key"]}
    series = []
    for offset in range(count - 1, -1, -1):
        day_key = time.strftime("%Y-%m-%d", time.localtime((now - offset * DAY) / 1000))
        series.append((day_key, by_day.get(day_key, 0)))
    return series


def quota_meter_items(limits):
    items = []
    for limit in limits:
        remaining = remaining_percent(limit)
        tone = quota_tone(remaining)
        items.append({
            "title": limit_label(limit),
            "value": clamp_ratio(None if remaining is None else remaining / 100.0),
            "color": tone_color(tone),
            "value_label": percent_label(remaining),
            "reset": reset_caption(limit),
        })
    return items


WINDOWS = {"1": "近 24 小时", "3": "近 3 天", "7": "近 7 天", "14": "近 14 天",
           "30": "近 30 天", "0": "全部"}
MODES = {"delta": "近 N 天增量", "cumulative": "全部存量累计"}
SOURCES = {"*": "全部来源", "local": "本地创建", "bot": "Bot 创建", "participated": "含 Bot 参与"}
DIMENSIONS = {"model": "按模型", "workspace_id": "按工作区", "runner_id": "按执行器", "origin_type": "按来源"}
SORTS = {"total_tokens": "总消耗", "uncached": "未命中输入", "output_tokens": "输出", "activity": "最近活跃"}


def row(*children, gap="sm", wrap=True, node_style=None):
    node = dict(kind="box", direction="row", align="center", gap=gap, wrap=wrap, children=list(children))
    if node_style:
        node["node_style"] = node_style
    return node


def card(*children, node_style=None, **attrs):
    node = dict(kind="box", direction="column", gap="sm", children=list(children), **attrs)
    node["node_style"] = node_style or panel_card_style(padding=12, radius=12)
    return node


def grid(columns, width, children):
    return dict(kind="grid", columns=columns, min_column_width=width, gap="sm", children=children)


def caption(value):
    return text(value, "caption", "muted")


def button(action, label, **attrs):
    return dict(kind="button", action_id=action, label=label, size="sm", **attrs)


def choice(name, options, selected):
    return dict(kind="segmented", key=name, action_id=name, selected=selected,
                options=[dict(value=k, label=v) for k, v in options.items()])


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
        header = [row(
            text("会话用量与额度分析", "heading", node_style={"text_color": "$text.primary"}),
            choice("analysis_mode", MODES, self.mode),
            caption(f"追踪始于 {stamp(ledger.tracking_started_at_ms)}"),
            button("refresh_accounts", "刷新额度", icon="refresh-cw",
                   disabled=bool(panel.refresh_requests), node_style=action_button_style()),
        )]
        if ledger.degraded_reason:
            header.append(dict(kind="alert", message=ledger.degraded_reason, tone="warning"))
        if not cumulative:
            header.append(row(choice("analysis_days", WINDOWS, None if self.custom else str(days)),
                              button("analysis_custom", f"自定义 · {days}天" if self.custom else "自定义天数",
                                     tone="primary" if self.custom else "ghost",
                                     node_style=None if self.custom else action_button_style())))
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
                   tone="secondary" if action == self.open_filter else "outline",
                   node_style=action_button_style())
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

        stats = [
            ("总 Token", compact(report["total_tokens"]), "含首采基线" if cumulative else "追踪期内新增"),
            ("未命中输入", compact(report["uncached"]), "仅统计输入和命中均已知的样本"),
            ("缓存命中率", percent_label(report["hit_rate"]), f"缓存写入 {compact(report['cache_write_tokens'])}"),
            ("输出 Token", compact(report["output_tokens"]), f"推理 Token {compact(report['reasoning_tokens'])}"),
        ]
        body = [grid(4, 180, [
            dict(kind="box", direction="column", node_style=kpi_tile_style(padding=(10, 12), radius=12, interactive=True),
                 children=[dict(kind="stat", label=k, value=v, hint=h)])
            for k, v, h in stats
        ])]

        # 概览仪表行：缓存命中率圆环 + 消耗趋势折线图
        hit_rate = report["hit_rate"]
        hit_tone = "success" if hit_rate is not None and hit_rate >= 50 else ("info" if hit_rate is not None else "muted")
        trend_series = build_recent_day_series(report["days"], now, min(max(days or 7, 7), 30))
        if len(report["days"]) >= 2:
            spark_points = [d["total_tokens"] or 0 for d in reversed(report["days"][:30])]
            spark_note = f"共 {len(report['days'])} 个活跃日趋势"
        else:
            spark_points = [val for _, val in trend_series]
            spark_note = f"近 {len(trend_series)} 天消耗走势"
        hero_cache = card(
            dict(kind="box", direction="row", align="center", gap="md", children=[
                ring_chart("analysis-cache-ring", hit_rate, tone_color(hit_tone),
                           size=78, ring_width=7, subtitle="缓存命中"),
                dict(kind="box", direction="column", gap="xs", grow=True, children=[
                    text("缓存复用效率", "label"),
                    caption(f"未命中输入 {compact(report['uncached'])}"),
                    caption(f"缓存写入 {compact(report['cache_write_tokens'])}"),
                ]),
            ]),
            key="analysis-hero-cache",
            node_style=hero_card_style(padding=(12, 14), radius=12, interactive=True),
        )
        hero_trend = card(
            row(text("消耗趋势", "label"), dict(kind="spacer", size="flex"), caption(spark_note)),
            sparkline_chart("analysis-trend-sparkline", spark_points, color="$accent", height=54, area=True),
            key="analysis-hero-trend",
            node_style=hero_card_style(padding=(12, 14), radius=12, interactive=True),
        )
        body.append(grid(2, 280, [hero_cache, hero_trend]))

        if report["has_cross_window_catchup"]:
            body.append(dict(kind="alert", tone="warning",
                             message=f"总量含跨窗口离线补差 {compact(report['catchup_tokens'])} Token，属于估算，未计入每日分布。"))
        if not report["samples"]:
            body.append(dict(kind="empty_state", title="当前筛选范围暂无累计用量" if cumulative else "所选时间范围暂无新增用量"))
            if not cumulative and report["has_baseline"]:
                body.append(button("analysis_mode", "查看存量历史累计", payload={"value": "cumulative"},
                                   node_style=action_button_style()))

        quotas = []
        for runner, account in panel.accounts.items():
            if self.runner not in ("*", runner):
                continue
            plan = (account.get("plan") or {}).get("label")
            title = runners.get(runner, runner)
            heading = [text(title, "label")]
            if plan:
                heading.append(dict(kind="badge", label=plan, tone="muted"))
            if account.get("state") != "ok" or not account.get("limits"):
                quotas.append(card(row(*heading), caption("暂无可用额度数据"),
                                   key=f"analysis-quota-{runner}",
                                   node_style=panel_card_style(padding=12, radius=12)))
                continue
            limits = account["limits"]
            worst_tone = "info"
            for limit in limits:
                t = quota_tone(remaining_percent(limit))
                if t == "danger":
                    worst_tone = "danger"
                    break
                if t == "warning":
                    worst_tone = "warning"
            nodes = [
                row(*heading, dict(kind="spacer", size="flex"), caption("剩余额度")),
                meter_chart(f"analysis-quota-meter-{runner}", quota_meter_items(limits)),
            ]
            for limit in limits:
                sample = comparisons.get((runner, limit.get("id") or limit.get("label") or "", limit.get("window_minutes")))
                if sample:
                    nodes.append(caption(
                        f"{limit_label(limit)}：{sample['label']} · 采样 {stamp(sample['sample_start_ms'])} 至 {stamp(sample['sample_end_ms'])}"
                    ))
            quotas.append(card(
                *nodes,
                key=f"analysis-quota-{runner}",
                node_style=panel_card_style(padding=12, radius=12, tone=worst_tone, interactive=True),
            ))
        body.extend([text("执行器全局套餐额度观测", "title"),
                     caption("执行器全局额度，不按工作区/来源拆分，不归因单会话 · " +
                             ("所选范围超过保留期，仅展示近 90 天采样" if not days or days > 90 else "最长保留 90 天采样")),
                     grid(2, 300, quotas) if quotas else caption("暂无额度快照")])

        daily, daily_controls = self.page("daily", report["days"], 14)
        note = "按本地日期统计，近 24 小时可跨两个自然日" if days == 1 else "按本地日期统计，仅展示有增量的日期"
        if cumulative:
            note = "仅展示追踪期增量，首采基线无法按日分配"
        daily_chart = []
        if daily:
            daily_groups = [
                {
                    "label": d["day_key"][5:] if len(d["day_key"]) >= 10 else d["day_key"],
                    "series": [{
                        "value": clamp_bar_value(d["total_tokens"]),
                        "color": "$accent",
                        "label": f"{d['day_key']} · {compact(d['total_tokens'])}",
                    }],
                }
                for d in reversed(daily)
            ]
            daily_chart.append(bar_chart("analysis-daily-bar", daily_groups, height=132))
            daily_chart.append(dict(kind="key_value", items=[
                {"key": d["day_key"], "value": compact(d["total_tokens"])} for d in daily[:6]
            ]))
        else:
            daily_chart.append(caption("暂无每日增量"))
        left = card(text("每日消耗分布", "title"), caption(note), *daily_chart, *daily_controls,
                    key="analysis-daily-card",
                    node_style=panel_card_style(padding=12, radius=12))

        groups, group_controls = self.page("breakdown", report["groups"], 14)
        labels = {"workspace_id": workspaces, "runner_id": runners, "origin_type": SOURCES}.get(self.dimension, {})
        breakdown_nodes = []
        if groups:
            bar_groups = [
                {
                    "label": short_label(labels.get(g["name"], g["name"] or "未知"), 8),
                    "series": [{
                        "value": clamp_bar_value(g["total_tokens"]),
                        "color": SERIES_TOKENS[idx % len(SERIES_TOKENS)],
                        "label": f"{labels.get(g['name'], g['name'] or '未知')} · {compact(g['total_tokens'])}",
                    }],
                }
                for idx, g in enumerate(groups)
            ]
            breakdown_nodes.append(bar_chart("analysis-breakdown-bar", bar_groups, height=132))
            breakdown_nodes.append(dict(kind="key_value", items=[
                {
                    "key": labels.get(g["name"], g["name"] or "未知"),
                    "value": f"{compact(g['total_tokens'])} · 命中 {percent_label(g['hit_rate'])}",
                }
                for g in groups[:6]
            ]))
        else:
            breakdown_nodes.append(caption("暂无数据"))
        right = card(text("维度拆解", "title"), choice("analysis_dimension", DIMENSIONS, self.dimension),
                     *breakdown_nodes, *group_controls,
                     key="analysis-breakdown-card",
                     node_style=panel_card_style(padding=12, radius=12))

        body.extend([grid(2, 340, [left, right]),
                     row(text("高消耗会话排行", "title"), choice("analysis_sort", SORTS, self.sort))])
        sessions, session_controls = self.page("ranking", report["sessions"], 20)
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
            body.append(card(
                row(heading, *(dict(kind="badge", label=b, tone="muted") for b in badges if b)),
                caption(f"总 Token {compact(item['total_tokens'])} · {details(item)} · 输出 {compact(item['output_tokens'])} · {activity}"),
                node_style=panel_card_style(padding=(10, 12), radius=10, interactive=not deleted),
                **action,
            ))
        body.extend(session_controls)
        content = dict(kind="box", direction="column", max_width=1120, gap="md", children=body)
        scroll = dict(kind="scroll", grow=True, key="analysis-scroll", children=[
            dict(kind="box", direction="column", align="center", children=[content])])
        return dict(kind="box", direction="column", grow=True, gap="sm", children=[*header, scroll])
