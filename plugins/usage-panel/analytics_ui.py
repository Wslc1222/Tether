"""分析标签页、右侧面板和浮卡共用的声明式 GPUI 组件。"""

from datetime import date, timedelta
import math
import time

from ledger import now_ms, remaining_percent


MISSING = "—"
GENERIC_LIMIT_LABELS = {"主要额度", "次要额度", "额度窗口"}
CHART_LIMIT = 1_000_000_000.0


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
    return "warning" if remaining <= 20 else "accent"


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
        node["node_style"] = {"gap": 8}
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
        cleaned *= 2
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
    today = date.fromtimestamp(now / 1000)
    for offset in range(count - 1, -1, -1):
        day_key = (today - timedelta(days=offset)).isoformat()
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


WINDOWS = {"1": "24h", "3": "3天", "7": "7天", "14": "14天", "30": "30天", "0": "全部"}
MODES = {"delta": "近 N 天增量", "cumulative": "全部存量累计"}
SOURCES = {"*": "全部来源", "local": "本地创建", "bot": "Bot 创建", "participated": "含 Bot 参与"}
DIMENSIONS = {"model": "模型", "workspace_id": "工作区", "runner_id": "执行器", "origin_type": "来源"}
SORTS = {"total_tokens": "总消耗", "uncached": "未命中输入", "output_tokens": "输出", "activity": "最近活跃"}


def icon_well(name, *, size=15, box_size=30, radius=10):
    return dict(
        kind="box",
        width=box_size,
        height=box_size,
        align="center",
        justify="center",
        node_style=dict(
            bg="$surface.elevated",
            border_width=1,
            border_color="$border.hairline",
            radius=radius,
            elevation="card",
            inner_highlight=True,
            flex_shrink=0,
        ),
        children=[dict(kind="icon", name=name, size=size, tone="accent")],
    )


def row(*children, gap="sm", wrap=True, node_style=None):
    node = dict(kind="box", direction="row", align="center", gap=gap, wrap=wrap, children=list(children))
    if node_style:
        node["node_style"] = node_style
    return node


def card(*children, node_style=None, **attrs):
    node = dict(kind="box", direction="column", gap="sm", children=list(children), **attrs)
    node["node_style"] = dict(padding=12, radius=14, border_width=1, border_color="$border.hairline",
                              bg="$surface.elevated", inner_highlight=True, elevation="card", flex_shrink=0)
    if node_style:
        node["node_style"].update(node_style)
    return node


def grid(columns, width, children):
    return dict(kind="grid", columns=columns, min_column_width=width, gap="sm", children=children)


def caption(value):
    return text(value, "caption", "muted")


def button(action, label, **attrs):
    return dict(kind="button", action_id=action, label=label, size="xs", **attrs)


def choice(name, options, selected):
    return dict(kind="segmented", key=name, action_id=name, selected=selected,
                options=[dict(value=k, label=v) for k, v in options.items()])


def stamp(ms):
    return time.strftime("%Y-%m-%d %H:%M", time.localtime(ms / 1000))


def kpi(label, value, unit=None, hint=None, highlight=False, *, soft=False):
    stat = dict(kind="stat", label=label, value=value)
    if unit:
        stat["unit"] = unit
    if hint:
        stat["hint"] = hint
    if highlight:
        stat["node_style"] = dict(text_color="$accent.text")
    if soft:
        return card(stat, node_style=dict(padding=[6, 8], radius=10, elevation="none",
                                          inner_highlight=False,
                                          bg="$tint.soft" if highlight else "$surface.soft",
                                          border_color="$border.hairline"))
    return card(stat, node_style=dict(padding=[10, 12], radius=12,
                                      bg="$surface.elevated",
                                      border_color="$border.hairline"))


def cache_rows(hit, miss, write):
    return dict(kind="key_value", items=[
        dict(key=label, value=compact(value))
        for label, value in (("命中输入", hit), ("未命中输入", miss), ("缓存写入", write))
    ])


def brand(runner, size=18):
    return dict(kind="icon", name=f"runner:{runner}", size=size)


def runner_status(account):
    state = account.get("state")
    if state != "ok":
        return None, {"signed_out": "未登录", "error": "刷新失败", "unsupported": "不支持"}.get(state, "尚未获取")
    values = (remaining_percent(limit) for limit in account.get("limits", []))
    low = min((v for v in values if v is not None), default=None)
    if low is None:
        return None, "暂无数据"
    return low, "告急" if low <= 5 else "偏低" if low <= 20 else "正常"


def quota_card(runner, name, account, slot, samples=None, folded=False):
    low, status = runner_status(account)
    tone = quota_tone(low)
    heading = [brand(runner), text(name, "label")]
    plan = (account.get("plan") or {}).get("label")
    if plan:
        heading.append(dict(kind="badge", label=plan, tone="muted"))
    heading.extend([dict(kind="spacer", size="flex"), dict(kind="badge", label=status, tone=tone)])
    head = row(*heading, wrap=False, gap="xs")
    children = [head]
    limits = account.get("limits") if account.get("state") == "ok" else None
    if not folded and not limits:
        message = {"未登录": "请在执行器中登录后刷新额度", "刷新失败": "无法获取套餐额度，请稍后刷新",
                   "不支持": "该执行器暂不支持额度查询"}.get(status, "暂无额度数据")
        children.append(caption(message))
    elif not folded:
        for i, (limit, item) in enumerate(zip(limits, quota_meter_items(limits))):
            sample = (samples or {}).get((runner, limit.get("id") or limit.get("label") or "", limit.get("window_minutes")))
            label = sample["label"] if sample else "持续追踪中"
            change = {"持续追踪中": "采样不足", "已重置周期": "已重置 · 不可比",
                      "套餐变更": "套餐变更 · 不可比"}.get(label, label)
            history = [caption(change)]
            if sample:
                start, end = (stamp(sample[k]) for k in ("sample_start_ms", "sample_end_ms"))
                dates = start[5:10] if start[:10] == end[:10] else f"{start[5:10]} – {end[5:10]}"
                history.extend([dict(kind="spacer", size="flex"), dict(kind="box", fit_content=True,
                                tooltip=f"{start} 至 {end}", children=[caption(dates)])])
            children.append(dict(kind="column", gap="xs", children=[
                meter_chart(f"{slot}-meter-{runner}-{i}", [item]), row(*history, gap="xs", wrap=False),
            ]))
    return card(*children, key=f"{slot}-card-{runner}")


def daily_bars(key, points):
    return bar_chart(key, [dict(label=day[5:], series=[
        dict(value=clamp_bar_value(value), color="$accent", label=f"{day} · {compact(value)}")
    ]) for day, value in points])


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
        if action == "analysis_clear":
            self.runner = self.workspace = self.source = "*"
        elif action == "analysis_days" and value in WINDOWS:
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
                button("analysis_page", "上一页", icon="chevron-left", icon_only=True, tone="ghost", payload=dict(section=section, value=index-1), disabled=index == 0),
                caption(f"{index+1} / {last+1}"),
                button("analysis_page", "下一页", icon="chevron-right", icon_only=True, tone="ghost", payload=dict(section=section, value=index+1), disabled=index == last)))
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
        runners = {r: r for r in [*report["runners"], *panel.accounts]}
        runners.update({r: v.get("display_name") or r for r, v in panel.runners.items()})
        workspaces = {k: v or k for k, v in report["workspaces"].items()}
        workspaces.update(ledger.workspaces)
        spacer = dict(kind="spacer", size="flex")
        tracked = stamp(ledger.tracking_started_at_ms)[:10].replace("-", "/")
        header = [row(
            icon_well("gauge", size=15, box_size=30, radius=10),
            dict(kind="column", gap="none", children=[
                text("用量与额度分析", "title"),
                caption(f"自 {tracked} 追踪 · {panel.updated_label()}"),
            ]),
            spacer,
            choice("analysis_mode", MODES, self.mode),
            button("refresh_accounts", "刷新额度", icon="refresh-cw", disabled=bool(panel.refresh_requests),
                   node_style=dict(radius=999)),
            gap="sm",
        )]
        filters = {
            "analysis_runner": ({"*": "全部执行器", **runners}, self.runner),
            "analysis_workspace": ({"*": "全部工作区", **workspaces}, self.workspace),
            "analysis_source": (SOURCES, self.source),
        }
        if cumulative:
            controls = [caption("含追踪前基线 · 每日图表仅统计可归属日期的增量")]
        else:
            controls = [choice("analysis_days", WINDOWS, None if self.custom else str(days)),
                        button("analysis_custom", f"自定义 · {days}天" if self.custom else "自定义",
                               tone="primary" if self.custom else "ghost", node_style=dict(radius=999))]
        controls.append(spacer)
        for action, (options, selected) in filters.items():
            label = options.get(selected, selected)
            controls.append(button("analysis_filter", short_label(label, 14), key=action, tooltip=label,
                                   payload=dict(value=action), icon="chevron-down",
                                   tone="secondary" if selected != "*" or action == self.open_filter else "outline",
                                   node_style=dict(radius=999)))
        controls.append(button("analysis_clear", "清空", tone="ghost"))
        header.append(row(*controls, gap="xs"))
        if self.open_filter:
            options, selected = filters[self.open_filter]
            items, pages = self.page("filters", list(options.items()), 6)
            header.append(row(*[
                button(self.open_filter, short_label(label, 12), tooltip=label, payload=dict(value=value),
                       tone="secondary" if value == selected else "ghost", node_style=dict(radius=999))
                for value, label in items
            ], *pages, gap="xs", wrap=False))

        body = []
        if ledger.degraded_reason:
            body.append(dict(kind="alert", message=ledger.degraded_reason, tone="warning"))
        if report["has_cross_window_catchup"]:
            body.append(dict(kind="alert", tone="warning",
                             message=f"总量含跨窗口离线补差 {compact(report['catchup_tokens'])} Token，属于估算，未计入每日分布。"))
        total = report["total_tokens"]
        if report["samples"]:
            body.append(grid(4, 170, [
                kpi("总 Token", compact(total), hint=f"{len(report['sessions'])} 个会话", highlight=True),
                kpi("未命中输入", compact(report["uncached"]), hint=f"输入 {compact(report['input_tokens'])}"),
                kpi("缓存命中率", percent_label(report["hit_rate"]), hint=f"命中 {compact(report['cached_input_tokens'])}"),
                kpi("输出与推理 Token", compact(report["output_tokens"]), hint=f"含推理 {compact(report['reasoning_tokens'])}"),
            ]))
        else:
            body.append(dict(kind="empty_state", title="当前条件下没有用量记录"))
            if not cumulative and report["has_baseline"]:
                body.append(button("analysis_mode", "查看存量历史累计", payload=dict(value="cumulative")))

        quotas = [quota_card(rid, runners.get(rid, rid), panel.account(rid), "analysis", comparisons)
                  for rid in dict.fromkeys([*panel.runners, *panel.accounts]) if self.runner in ("*", rid)]
        body.extend([row(text("执行器全局额度", "label"), spacer, caption("不按工作区 / 来源拆分 · 最长保留 90 天采样")),
                     grid(min(4, len(quotas)), 265, quotas) if quotas else caption("暂无额度快照")])
        if report["samples"]:
            cache = card(text("缓存复用效率", "label"),
                         row(ring_chart("analysis-cache-ring", report["hit_rate"], "$status.ok",
                                        size=104, ring_width=8, subtitle="命中率"),
                             dict(kind="box", grow=True, children=[
                                 cache_rows(report["cached_input_tokens"], report["uncached"], report["cache_write_tokens"])
                             ]), wrap=False), key="analysis-hero-cache")
            daily = report["days"]
            if daily:
                # 补齐没有增量的自然日，避免把不连续的活跃日画成连续上涨。
                span = (date.fromtimestamp(now / 1000) - date.fromisoformat(daily[-1]["day_key"])).days + 1
                points = list(reversed(build_recent_day_series(daily, now, max(span, days))))
                peak, amount = max(points, key=lambda point: point[1])
                recent = points[:42]
                average = sum(n for _, n in recent) / len(recent)
                trend = card(row(text("消耗趋势", "label"), spacer,
                                 caption(f"峰值 {compact(max(n for _, n in recent))} · 日均 {compact(round(average))}")),
                             sparkline_chart("analysis-trend-sparkline", [n for _, n in reversed(recent)], height=90),
                             row(caption(recent[-1][0]), spacer, caption(recent[0][0])),
                             key="analysis-hero-trend")
                chunk, pages = self.page("daily", points, 7)
                bars = card(row(text("每日消耗分布", "label"), spacer, *pages),
                            caption(f"峰值 {peak} · {compact(amount)}　活跃 {sum(n > 0 for _, n in points)} 天"),
                            daily_bars("analysis-daily-bar", reversed(chunk)), key="analysis-daily-card")
            else:
                trend = card(text("消耗趋势", "label"), caption("暂无可归属日期的增量"))
                bars = card(text("每日消耗分布", "label"), caption("暂无每日增量"))
            groups, pages = self.page("breakdown", report["groups"], 8)
            names = {"workspace_id": workspaces, "runner_id": runners, "origin_type": SOURCES}.get(self.dimension, {})
            meters = []
            for group in groups:
                share = (group["total_tokens"] or 0) / total if total else 0
                meters.append(dict(title=names.get(group["name"]) or group["name"] or "未知",
                                   color="$accent", value=clamp_ratio(share), reset=f"{share:.1%}",
                                   value_label=f"{compact(group['total_tokens'])} · {percent_label(group['hit_rate'])} 命中"))
            breakdown = card(row(text("维度拆解", "label"), spacer, choice("analysis_dimension", DIMENSIONS, self.dimension)),
                             meter_chart("analysis-breakdown", meters), *pages, key="analysis-breakdown-card")
            body.append(grid(2, 340, [cache, trend, bars, breakdown]))

            sessions, pages = self.page("ranking", report["sessions"], 20)
            ranking = [row(text("高消耗会话排行", "label"), spacer, choice("analysis_sort", SORTS, self.sort),
                           node_style=dict(padding=[5, 7, 4, 7]))]
            for item in sessions:
                deleted = item["deleted"]
                title = dict(kind="badge", label="已删除会话", tone="muted") if deleted else text(item["title"] or "未命名会话", "label")
                labels = [item["model"], workspaces.get(item["workspace_id"]), SOURCES.get(item["origin_type"])]
                score = item[self.sort]
                metric = stamp(score) if self.sort == "activity" and score is not None else compact(score)
                note = (f"{percent_label(item['hit_rate'])} 命中" if self.sort == "total_tokens"
                        else f"共 {compact(item['total_tokens'])}")
                link = row(brand(item["runner_id"] or "", 20),
                           dict(kind="column", grow=True, gap="none", children=[title, caption(" · ".join(filter(None, labels)))]),
                           dict(kind="column", align="end", gap="none", children=[text(metric, "label"), caption(note)]),
                           wrap=False, node_style=dict(padding=[6, 8], radius=9))
                if not deleted:
                    link.update(action_id="analysis_session", payload=dict(session_id=item["session_id"]))
                    link["node_style"]["hover"] = dict(bg="$tint.soft")
                    link["children"].append(dict(kind="icon", name="chevron-right", size=14))
                ranking.append(link)
            body.append(card(*ranking, *pages, key="analysis-ranking", node_style=dict(padding=6, gap=2)))

        content = dict(kind="column", gap="md", node_style=dict(padding=[10, 20, 28, 20], max_width=1440),
                       children=body)
        return dict(kind="column", grow=True, gap="none", node_style=dict(bg="$canvas"), children=[
            dict(kind="column", gap="sm", node_style=dict(padding=[14, 20, 8, 20], flex_shrink=0),
                 children=header),
            dict(kind="scroll", grow=True, key="analysis-scroll", children=[content]),
        ])
