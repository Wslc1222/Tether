from __future__ import annotations

from collections import Counter
from pathlib import Path

from git_backend import Change

TONES = {"M": "warning", "A": "success", "D": "danger", "R": "info", "?": "muted"}
CARD_CATEGORIES = {"all": "全部", "modified": "修改", "added": "新增", "other": "删改"}
FILE_HEIGHT = 31
REPO_HEIGHT = 30
LIST_CHROME = 10  # 陶瓷列表卡上下内边距 4+4 与描边 1+1
PEEK_BASE_HEIGHT = 18  # 微预览上下外边距 6 + 内边距 10 + 描边 2
PEEK_LINE_HEIGHT = 16  # mono 行高
PEEK_NOTE_HEIGHT = PEEK_BASE_HEIGHT + PEEK_LINE_HEIGHT
# 桌面最小高度 540，浮卡上沿 103、下沿 19。两种形态共用最小可用高度。
CARD_HEIGHT = min(480, 560, 540 - 103 - 19)
CARD_CHROME = 20 + 18 + 2  # 宿主内边距、物理拉手、描边


def row(children, *, height=None, gap=4, padding=0, **options):
    style = {"gap": gap, "padding": padding, **options.pop("node_style", {})}
    if height is not None:
        style.update(height=height, flex_shrink=0)
    return dict(kind="row", wrap=False, align="center", node_style=style, children=children, **options)


def flexible(label, tone="neutral", tooltip=None):
    return dict(kind="box", grow=True, tooltip=tooltip or label, children=[text(label, tone)])


def text(value: str, tone: str = "neutral") -> dict:
    return {"kind": "text", "value": value, "style": "caption", "tone": tone, "truncate": True}


def button(action: str, icon: str, label: str, **options) -> dict:
    return {"kind": "button", "icon_only": True, "icon": icon, "label": label,
            "action_id": action, "tooltip": label, "tone": "ghost", "size": "xs", **options}


def totals(added: int, deleted: int) -> list[dict]:
    return [dict(kind="text", value=value, style="caption", tone=tone, max_lines=1,
                 truncate=False, node_style=dict(flex_shrink=0))
            for value, tone in ((f"+{added}", "success"), (f"−{deleted}", "danger"))]


def change_category(change: Change) -> str:
    if change.status == "M":
        return "modified"
    if change.status in ("A", "?"):
        return "added"
    return "other"


def filter_by_category(changes: list[Change], category: str) -> list[Change]:
    if category == "all":
        return changes
    return [item for item in changes if change_category(item) == category]


def ceramic_style(*, radius=14, padding=None, margin=None, gap=None, **extra):
    style = dict(
        bg="$surface.elevated",
        border_width=1,
        border_color="$border.hairline",
        radius=radius,
        elevation="card",
        inner_highlight=True,
    )
    if padding is not None:
        style["padding"] = padding
    if margin is not None:
        style["margin"] = margin
    if gap is not None:
        style["gap"] = gap
    style.update(extra)
    return style


def peek_height(peek_diff) -> int:
    if not peek_diff:
        return 0
    if peek_diff.note:
        return PEEK_NOTE_HEIGHT
    return PEEK_BASE_HEIGHT + len(peek_diff.lines) * PEEK_LINE_HEIGHT


def micro_peek_node(repo_id: str, item: Change, peek_diff) -> dict:
    if peek_diff.note:
        children = [dict(kind="text", value=peek_diff.note, style="caption", tone="muted",
                         max_lines=1, truncate=True)]
    else:
        children = []
        for kind, code in peek_diff.lines:
            if kind == "add":
                prefix, tone = "+", "success"
            elif kind == "del":
                prefix, tone = "−", "danger"
            else:
                prefix, tone = " ", "muted"
            children.append(dict(kind="text", value=f"{prefix} {code}", style="mono", tone=tone,
                                 max_lines=1, truncate=True))
    return dict(
        kind="box",
        key="overview-peek",
        action_id="overview.select",
        payload=dict(repo_id=repo_id, path=item.path),
        tooltip="点击打开完整 Diff 编辑器",
        accent_bar=True,
        border=True,
        node_style=dict(
            bg="$surface.soft",
            border_width=1,
            border_color="$border.hairline",
            radius=9,
            padding=[5, 8, 5, 8],
            margin=[2, 4, 4, 22],
            gap=0,
            hover=dict(bg="$tint.soft"),
        ),
        children=children,
    )


def summary(changes):
    added = sum(c.additions for c in changes)
    deleted = sum(c.deletions for c in changes)
    total = added + deleted
    segments = [
        dict(kind="box", children=[], height=3,
             node_style=dict(bg=color, flex_grow=100 * n / total, width=0))
        for n, color in ((added, "$status.ok"), (deleted, "$status.error")) if n
    ]
    meter = row(segments, key="wd-meter", height=3, gap=2,
                node_style=dict(bg="$surface.inset", radius=999, overflow="hidden"))
    return dict(
        kind="column",
        gap="none",
        node_style=ceramic_style(radius=12, height=50, flex_shrink=0,
                                 margin=[6, 0, 4, 0], padding=[9, 11], gap=7),
        children=[
            row([flexible(f"{len(changes)} 个文件", tooltip="相对 HEAD，大文件不计入行数"),
                 *totals(added, deleted)], height=20, gap=7),
            meter,
        ],
    )


def path_suffixes(changes):
    suffixes = Counter()
    for item in changes:
        parts = Path(item.path).parts
        suffixes.update(parts[i:] for i in range(len(parts)))
    return suffixes


def status(item):
    return dict(kind="badge", label=item.status, tone=TONES[item.status],
                node_style=dict(radius=5, padding=[1, 4]))


def file_row(repo_id, item, suffixes, *, is_peek=False):
    path = Path(item.path)
    label = path.name
    if suffixes:
        parts = path.parts
        start = len(parts) - 1
        while start > 0 and suffixes[parts[start:]] > 1:
            start -= 1
        label = "/".join(parts[start:])
    if item.old_path:
        label = f"{Path(item.old_path).name} → {path.name}"
    children = [status(item), flexible(label)]
    if item.lines_omitted:
        children.append(dict(kind="badge", label="大文件", tone="muted", tooltip="超过 512 KiB，未统计行数"))
    else:
        children.extend(totals(item.additions, item.deletions))
    style = dict(radius=8, padding=[0, 6], gap=6, hover=dict(bg="$tint.soft"))
    select_box = dict(kind="box", direction="row", align="center", height=FILE_HEIGHT, border=False,
                      grow=True,
                      action_id="overview.select",
                      payload=dict(repo_id=repo_id, path=item.path),
                      tooltip=f"{item.old_path} → {item.path}" if item.old_path else item.path,
                      node_style=style, children=children)
    trigger = dict(
        kind="box",
        width=20,
        height=FILE_HEIGHT,
        align="center",
        justify="center",
        border=False,
        action_id="overview.peek",
        payload=dict(repo_id=repo_id, path=item.path),
        tooltip="收起预览" if is_peek else "预览 4 行差异",
        node_style=dict(radius=6, flex_shrink=0, hover=dict(bg="$tint.soft")),
        children=[dict(kind="icon", name="chevron-down" if is_peek else "chevron-right",
                       size=12, tone="accent" if is_peek else "muted")],
    )
    return row([trigger, select_box], height=FILE_HEIGHT, gap=1)


def repo_header(group, items, opened):
    return dict(kind="box", direction="row", height=REPO_HEIGHT, align="center", gap="xs",
                action_id="overview.toggle", payload=dict(repo_id=group.repo_id),
                tooltip=f"{group.label} · {group.repo.branch}",
                node_style=dict(radius=8, padding=[0, 3], hover=dict(bg="$surface.soft")), children=[
                    dict(kind="icon", name="chevron-down" if opened else "chevron-right", size=12),
                    flexible(group.label),
                    dict(kind="box", fit_content=True, max_width=92,
                         children=[text(group.repo.branch, "muted")],
                         node_style=dict(bg="$surface.inset", padding=[0, 5], radius=8)),
                    *totals(sum(c.additions for c in items), sum(c.deletions for c in items)),
                ])


def _node_vertical_space(node: dict) -> int:
    style = node.get("node_style") or {}
    height = style.get("height", 0)
    margin = style.get("margin", 0)
    if isinstance(margin, list):
        if len(margin) == 2:
            height += margin[0] * 2
        elif len(margin) == 4:
            height += margin[0] + margin[2]
    elif isinstance(margin, (int, float)):
        height += int(margin) * 2
    return int(height)


def overview(repositories, expanded, empty, *, hint="", category="all", page=0, peek_target=None, peek_diff=None):
    changes = [c for group in repositories.values() for c in group.changes]
    multi = len(repositories) > 1
    title = [flexible("工作区变更" if multi else next((g.repo.branch for g in repositories.values()), "Git"), "muted")]
    body = [summary(changes)]
    if hint:
        body.append(row([flexible(hint, "warning")], height=22, padding=[0, 2]))
    if any(c.lines_omitted for c in changes):
        body.append(row([text("行数不含超过 512 KiB 的文件", "muted")], height=22, padding=[0, 2]))
    if changes:
        filters = dict(kind="segmented", key="overview-category", action_id="overview.category",
                       selected=category, full_width=True,
                       options=[dict(value=k, label=v) for k, v in CARD_CATEGORIES.items()])
        body.append(row([dict(kind="box", grow=True, children=[filters])], height=36))
    else:
        body.append(row([flexible(empty, "muted")], height=38, padding=[0, 12],
                        node_style=ceramic_style(radius=12, margin=[4, 0, 0, 0])))

    # 顶栏与单张陶瓷文件列表卡之间所有行均有明确像素高度。跨页重复仓头，展开微 Diff 时预留精确高度。
    header_height = 30
    budget = (CARD_HEIGHT - CARD_CHROME - header_height - 40
              - sum(_node_vertical_space(n) for n in body) - LIST_CHROME)
    pages = [[]]
    remaining = budget
    peek_page = None
    for rid, group in repositories.items():
        items = filter_by_category(group.changes, category)
        if not items:
            continue
        opened = not multi or expanded.get(rid, True)
        header = repo_header(group, items, opened) if multi else None
        if multi:
            first_cost = FILE_HEIGHT + (peek_height(peek_diff) if peek_target == (rid, items[0].path) else 0)
            if remaining < REPO_HEIGHT + (first_cost if opened else 0) and pages[-1]:
                pages.append([])
                remaining = budget
            pages[-1].append(header)
            remaining -= REPO_HEIGHT
        if not opened:
            continue
        for item in items:
            is_peek = peek_target == (rid, item.path) and peek_diff is not None
            cost = FILE_HEIGHT + (peek_height(peek_diff) if is_peek else 0)
            if remaining < cost and pages[-1] and (not header or len(pages[-1]) > 1):
                pages.append([])
                remaining = budget
                if header:
                    pages[-1].append(header)
                    remaining -= REPO_HEIGHT
            pages[-1].append((rid, item, is_peek))
            if is_peek:
                peek_page = len(pages) - 1
            remaining -= cost

    if peek_page is not None:
        page = peek_page
    else:
        page = min(max(0, page), len(pages) - 1)
    if len(pages) > 1:
        title.append(row([
            button("overview.page", "chevron-left", "上一页", payload=dict(delta=-1), disabled=page == 0),
            text(f"{page+1}/{len(pages)}", "muted"),
            button("overview.page", "chevron-right", "下一页", payload=dict(delta=1), disabled=page+1 == len(pages)),
        ], key="overview-pagination", gap=0))
    title.append(button("overview.refresh", "refresh-cw", "刷新变更"))
    rows = []
    suffixes = {}
    for entry in pages[page]:
        if isinstance(entry, dict):
            rows.append(entry)
            continue
        rid, item, is_peek = entry
        if rid not in suffixes:
            suffixes[rid] = path_suffixes(repositories[rid].changes)
        rows.append(file_row(rid, item, suffixes[rid], is_peek=is_peek))
        if is_peek:
            rows.append(micro_peek_node(rid, item, peek_diff))
    if rows:
        body.append(dict(kind="column", key="overview-files", gap="none",
                         node_style=ceramic_style(radius=14, padding=4, gap=0),
                         children=rows))
    return dict(kind="column", gap="none", children=[row(title, height=header_height, gap=5), *body]), page
